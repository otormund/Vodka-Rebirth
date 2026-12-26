//! Called only after the signed pair and held experimental selection pass.
//! A nonce is not a sandbox against arbitrary DLLs in the child process;
//! native user mods therefore cannot receive a proof nonce.
use super::*;
use super::output::ReceivedLine;
use crate::rebirth_experimental_policy::Lane;

const ENV: &str = "REBIRTH_EXPERIMENTAL_PROOF_NONCE";
const MARKER: &str = "REBIRTH_EXPERIMENTAL_PROOF_V1";
const FRESH: Duration = Duration::from_secs(7);

fn allowed_lane(kind: Kind, native_mods: bool, lane: Option<Lane>) -> Option<Lane> {
    if kind == Kind::Play && !native_mods { lane.filter(|lane| *lane != Lane::OpenNr) } else { None }
}

/// Only after verified public readiness, selection pinning and sanitization.
pub(super) fn prepare(
    command: &mut Command, kind: Kind, native_mods: bool, lane: Option<Lane>,
) -> Result<Option<Proof>> {
    command.env_remove(ENV);
    let Some(lane) = allowed_lane(kind, native_mods, lane) else { return Ok(None) };
    #[cfg(not(windows))]
    { let _ = lane; Ok(None) }
    #[cfg(windows)]
    {
        let nonce = crate::platform::proof_random_hex(16).context("Generating experimental runtime session proof")?;
        let proof = Proof::new(lane, &nonce).context("Invalid experimental runtime session proof")?;
        command.env(ENV, nonce);
        Ok(Some(proof))
    }
}

/// Separate control records from ordinary diagnostic/log output, including
/// malformed records. Never persist or send the session nonce to the UI.
pub(super) fn is_reserved_record(line: &Line) -> bool {
    line.text.starts_with(MARKER)
}

pub(super) struct Proof {
    lane: Lane,
    expected: String,
    last_seen: Option<Instant>,
}

impl Proof {
    fn new(lane: Lane, nonce: &str) -> Option<Self> {
        if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return None;
        }
        Some(Self { lane, expected: format!("{MARKER} {nonce} {}", lane.id()), last_seen: None })
    }

    pub(super) fn observe(&mut self, record: &ReceivedLine, now: Instant) {
        let line = &record.line;
        if line.source == "stdout" && record.exact_record
            && line.text == self.expected
            && now.checked_duration_since(record.captured_at).is_some_and(|age| age < FRESH)
            && self.last_seen.is_none_or(|last| record.captured_at > last)
        {
            self.last_seen = Some(record.captured_at);
        }
    }

    pub(super) fn working(&mut self, now: Instant, live: bool) -> Option<&'static str> {
        if !live || !self.last_seen.is_some_and(|last| now.checked_duration_since(last).is_some_and(|age| age < FRESH)) {
            self.last_seen = None;
        }
        self.last_seen.map(|_| self.lane.id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NONCE: &str = "0123456789abcdef0123456789abcdef";
    const OTHER: &str = "1123456789abcdef0123456789abcdef";
    fn record(source: &'static str, text: impl Into<String>, captured_at: Instant) -> ReceivedLine {
        ReceivedLine { line: Line { source, text: text.into() }, exact_record: true, captured_at }
    }
    fn proof_line(nonce: &str, lane: Lane) -> String {
        format!("{MARKER} {nonce} {}", lane.id())
    }

    #[test]
    fn exact_stdout_current_nonce_and_selected_lane_are_required() {
        let now = Instant::now();
        let mut proof = Proof::new(Lane::Latewarp, NONCE).unwrap();
        let exact = proof_line(NONCE, Lane::Latewarp);
        for bad in [
            proof_line(OTHER, Lane::Latewarp),
            proof_line(NONCE, Lane::SignedNr),
            proof_line(&NONCE.to_ascii_uppercase(), Lane::Latewarp),
            format!("timestamp {exact}"), format!("{exact} "),
            format!("{exact} unexpected"), exact.replacen(' ', "  ", 1),
            exact.replacen(' ', "\t", 1), format!("{exact} [truncated]"),
        ] {
            proof.observe(&record("stdout", bad, now), now);
            assert_eq!(proof.working(now, true), None);
        }
        for source in ["stderr", "launcher", "file"] {
            proof.observe(&record(source, &exact, now), now);
            assert_eq!(proof.working(now, true), None);
        }
        proof.observe(&record("stdout", exact, now), now);
        assert_eq!(proof.working(now, true), Some("dlss-latewarp"));
        let mut next = Proof::new(Lane::Latewarp, OTHER).unwrap();
        next.observe(&record("stdout", proof_line(NONCE, Lane::Latewarp), now), now);
        assert_eq!(next.working(now, true), None);
        assert!(Proof::new(Lane::Latewarp, "bad-nonce").is_none());
        assert!(Proof::new(Lane::Latewarp, &NONCE.to_ascii_uppercase()).is_none());
    }

    #[test]
    fn fresh_observation_expires_without_any_log_and_cannot_be_extended_by_stale_queue() {
        let start = Instant::now();
        let mut proof = Proof::new(Lane::SignedNr, NONCE).unwrap();
        let line = proof_line(NONCE, Lane::SignedNr);
        proof.observe(&record("stdout", &line, start), start);
        assert_eq!(proof.working(start + Duration::from_secs(6), true), Some("dlss-nr"));
        let refresh = start + Duration::from_secs(2);
        proof.observe(&record("stdout", &line, refresh), refresh);
        let delayed = start + Duration::from_secs(8);
        proof.observe(&record("stdout", &line, start), delayed);
        assert_eq!(proof.working(delayed, true), Some("dlss-nr"));
        let expired = start + Duration::from_secs(9);
        assert_eq!(proof.working(expired, true), None);
        proof.observe(&record("stdout", &line, refresh), expired);
        assert_eq!(proof.working(expired, true), None);
        proof.observe(&record("stdout", &line, expired), expired);
        assert_eq!(proof.working(expired, true), Some("dlss-nr"));
        assert_eq!(proof.working(expired, false), None);
        assert_eq!(proof.working(expired, true), None);
    }

    #[test]
    fn raw_reader_requires_an_exact_completed_record_before_proof() {
        let line = proof_line(NONCE, Lane::Latewarp);
        let mut p = Proof::new(Lane::Latewarp, NONCE).unwrap();
        for ending in ["", "\r\r\n", "\n", "\r\n"] {
            let (send, recv) = mpsc::sync_channel(1);
            let input = format!("{line}{ending}");
            read_process_lines(input.as_bytes(), "stdout", send);
            let raw = recv.recv().unwrap();
            assert!(is_reserved_record(&raw.line));
            let now = Instant::now();
            p.observe(&raw, now);
            assert_eq!(p.working(now, true), matches!(ending, "\n" | "\r\n").then_some("dlss-latewarp"));
            p.working(now, false);
        }
    }

    #[test]
    fn native_mods_and_non_play_kinds_cannot_receive_a_proof_nonce() -> Result<()> {
        let mut cmd = Command::new("never-spawn-proof-fixture.exe");
        for (kind, native, lane) in [
            (Kind::Play, true, Some(Lane::Latewarp)),
            (Kind::Play, false, None),
            (Kind::Shaders, false, Some(Lane::Latewarp)),
            (Kind::Profile, false, Some(Lane::Latewarp)),
        ] {
            cmd.env(ENV, NONCE);
            assert!(prepare(&mut cmd, kind, native, lane)?.is_none());
            assert!(!cmd.get_envs().any(|(key, value)| key == ENV && value.is_some()));
        }
        #[cfg(windows)]
        for lane in [Lane::Latewarp, Lane::SignedNr] {
            let p = prepare(&mut cmd, Kind::Play, false, Some(lane))?.unwrap();
            let nonce = cmd.get_envs().find(|(key, _)| *key == ENV).and_then(|(_, value)| value)
                .and_then(|value| value.to_str()).unwrap();
            assert_ne!(nonce, NONCE);
            assert_eq!(p.expected, proof_line(nonce, lane));
        }
        Ok(())
    }
}
