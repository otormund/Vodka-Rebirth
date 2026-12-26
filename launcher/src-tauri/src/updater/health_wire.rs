//! Phase C bounded health handoff. No launch/IPC registration, process or
//! file access is performed here. Real callers must authenticate the pending
//! signed receipt, exact process handles and inherited pipe endpoints first.
use std::{ffi::OsStr, io::Read};

pub(crate) const PROTOCOL: u32 = 1;
pub(crate) const HEALTH_ARG: &str = "--rebirth-update-health";
pub(crate) const HEALTH_WINDOW: &str = "rebirth-health";
pub(crate) const REQUEST_HANDLE_ENV: &str = "REBIRTH_HEALTH_REQUEST_HANDLE";
pub(crate) const ACK_HANDLE_ENV: &str = "REBIRTH_HEALTH_ACK_HANDLE";
pub(crate) const EMBEDDED_INDEX: &str = "http://tauri.localhost/index.html";
pub(crate) const EMBEDDED_ROOT: &str = "http://tauri.localhost/";
pub(crate) const FRAME_LEN: usize = 96;
const REQUEST_MAGIC: &[u8; 8] = b"RBH1REQ\0";
const ACK_MAGIC: &[u8; 8] = b"RBH1ACK\0";
type WireResult<T> = Result<T, &'static str>;

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Binding {
    txid: [u8; 16],
    digest: [u8; 32],
    nonce: [u8; 32],
    child_pid: u32,
    worker_pid: u32,
}

fn hex<const N: usize>(value: &str) -> WireResult<[u8; N]> {
    let bytes = value.as_bytes();
    if bytes.len() != 2 * N {
        return Err("Invalid health identity length");
    }
    let nibble = |c| match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err("Expected canonical lowercase health identity"),
    };
    let mut decoded = [0; N];
    for (i, pair) in bytes.chunks_exact(2).enumerate() {
        decoded[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    if decoded == [0; N] {
        return Err("Zero health identity");
    }
    Ok(decoded)
}

fn frame(reader: impl Read) -> WireResult<[u8; FRAME_LEN]> {
    // The writer must close its private endpoint. Reject every truncated or
    // overlong frame, including a valid frame followed by one extra byte.
    // The concrete worker must bound the blocking pipe wait by its deadline.
    let mut bytes = Vec::with_capacity(FRAME_LEN + 1);
    reader.take((FRAME_LEN + 1) as u64).read_to_end(&mut bytes)
        .map_err(|_| "Cannot read health frame")?;
    bytes.try_into().map_err(|_| "Invalid health frame length or trailing bytes")
}

impl Binding {
    pub(crate) fn from_hex(txid: &str, digest: &str, nonce: [u8; 32], child_pid: u32, worker_pid: u32) -> WireResult<Self> {
        Self { txid: hex(txid)?, digest: hex(digest)?, nonce, child_pid, worker_pid }.validate()
    }

    fn validate(self) -> WireResult<Self> {
        if self.txid == [0; 16] || self.digest == [0; 32] || self.nonce == [0; 32]
            || self.child_pid == 0 || self.worker_pid == 0 || self.child_pid == self.worker_pid {
            return Err("Invalid health transaction, nonce or process identity");
        }
        Ok(self)
    }

    fn encode(&self, magic: &[u8; 8]) -> [u8; FRAME_LEN] {
        let mut result = [0; FRAME_LEN];
        result[..8].copy_from_slice(magic);
        result[8..24].copy_from_slice(&self.txid);
        result[24..56].copy_from_slice(&self.digest);
        result[56..88].copy_from_slice(&self.nonce);
        result[88..92].copy_from_slice(&self.child_pid.to_le_bytes());
        result[92..96].copy_from_slice(&self.worker_pid.to_le_bytes());
        result
    }

    fn decode(bytes: [u8; FRAME_LEN], expected_magic: &[u8; 8]) -> WireResult<Self> {
        if &bytes[..8] != expected_magic { return Err("Wrong health frame type or protocol"); }
        // The preceding fixed-size conversion guarantees all ranges.
        Self {
            txid: bytes[8..24].try_into().unwrap(),
            digest: bytes[24..56].try_into().unwrap(),
            nonce: bytes[56..88].try_into().unwrap(),
            child_pid: u32::from_le_bytes(bytes[88..92].try_into().unwrap()),
            worker_pid: u32::from_le_bytes(bytes[92..96].try_into().unwrap()),
        }.validate()
    }

    pub(crate) fn manifest_digest(&self) -> &[u8; 32] { &self.digest }
    pub(crate) fn child_pid(&self) -> u32 { self.child_pid }
    pub(crate) fn worker_pid(&self) -> u32 { self.worker_pid }
    pub(crate) fn txid(&self) -> &[u8; 16] { &self.txid }

    pub(crate) fn request_frame(&self) -> [u8; FRAME_LEN] { self.encode(REQUEST_MAGIC) }
    fn ack_frame(&self) -> [u8; FRAME_LEN] { self.encode(ACK_MAGIC) }

    pub(crate) fn read_request(reader: impl Read) -> WireResult<Self> {
        Self::decode(frame(reader)?, REQUEST_MAGIC)
    }

    // The concrete worker supplies PID and successful completion status from
    // its exact retained PROCESS handle, never a PID/exit code provided by JS.
    pub(crate) fn accept_ack(&self, reader: impl Read, observed_pid: u32, observed_exit: Option<i32>) -> WireResult<()> {
        if observed_pid != self.child_pid || observed_exit != Some(0) {
            return Err("Health candidate did not exit successfully as the expected child");
        }
        let ack = Self::decode(frame(reader)?, ACK_MAGIC)?;
        if &ack != self { return Err("Health ACK does not match the exact worker challenge"); }
        Ok(())
    }
}

// Only native callers can construct this adapter, after full signature,
// pending receipt and pair verification. A renderer can prove frontend
// readiness, not supply the worker challenge or the verified manifest digest.
pub(crate) struct HealthSession {
    binding: Binding,
    frontend_token: [u8; 16],
    attempted: bool,
}

impl HealthSession {
    pub(crate) fn new(binding: Binding, actual_child_pid: u32, actual_parent_pid: u32,
        verified_pending_digest: &[u8; 32], frontend_token: &str) -> WireResult<Self> {
        if actual_child_pid != binding.child_pid || actual_parent_pid != binding.worker_pid
            || verified_pending_digest != &binding.digest {
            return Err("Health process or authenticated pending receipt differs from worker challenge");
        }
        Ok(Self { binding, frontend_token: hex(frontend_token)?, attempted: false })
    }

    // One proof attempt, even when invalid. The caller must abort the health
    // process on rejection, never fall through to regular launcher startup.
    pub(crate) fn complete(&mut self, window: &str, url: &str, protocol: u32, proof: &str) -> WireResult<[u8; FRAME_LEN]> {
        if std::mem::replace(&mut self.attempted, true) {
            return Err("Health frontend proof already attempted");
        }
        if window != HEALTH_WINDOW || !matches!(url, EMBEDDED_INDEX | EMBEDDED_ROOT)
            || protocol != PROTOCOL || hex::<16>(proof)? != self.frontend_token {
            return Err("Invalid isolated health frontend proof");
        }
        Ok(self.binding.ack_frame())
    }
}

// The caller supplies argv excluding the binary name. A malformed/extra
// health argument is an error, never a signal to enter the normal application.
pub(crate) fn requested<'a>(args: impl IntoIterator<Item = &'a OsStr>) -> WireResult<bool> {
    let args: Vec<_> = args.into_iter().collect();
    if !args.iter().any(|arg| arg.to_string_lossy().to_ascii_lowercase().starts_with(HEALTH_ARG)) {
        return Ok(false);
    }
    if args.as_slice() == [OsStr::new(HEALTH_ARG)] { Ok(true) }
    else { Err("Health mode takes exactly one private startup switch") }
}

pub(crate) fn pipe_handles(read: &str, write: &str) -> WireResult<(usize, usize)> {
    let parse = |value: &str| -> WireResult<usize> {
        let handle = value.parse::<usize>().map_err(|_| "Invalid inherited health pipe handle")?;
        if handle == 0 || handle == usize::MAX || handle.to_string() != value {
            return Err("Invalid inherited health pipe handle");
        }
        Ok(handle)
    };
    let read = parse(read)?;
    let write = parse(write)?;
    if read == write { return Err("Health request and ACK handles must be distinct"); }
    // Validation of actual HANDLE type, access, inheritance and parent occurs
    // in the Windows worker adapter, never from these decimal strings alone.
    Ok((read, write))
}

// Any private marker without the exact switch and both endpoints is an
// invalid health launch, never a request to enter ordinary startup.
pub(crate) fn requested_with_handles<'a>(args: impl IntoIterator<Item=&'a OsStr>, read: Option<&str>, write: Option<&str>) -> WireResult<Option<(usize,usize)>> {
    match (requested(args)?, read, write) {
        (false, None, None) => Ok(None),
        (true, Some(read), Some(write)) => pipe_handles(read,write).map(Some),
        _ => Err("Health startup requires exactly both private pipe handles"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn binding() -> Binding {
        Binding::from_hex(
            "0123456789abcdef0123456789abcdef",
            &"a".repeat(64), [0x23; 32], 8123, 5432,
        ).unwrap()
    }
    const FRONTEND: &str = "00112233445566778899aabbccddeeff";
    fn session() -> HealthSession {
        HealthSession::new(binding(), 8123, 5432, &[0xaa; 32], FRONTEND).unwrap()
    }

    #[test]
    fn request_frame_has_exact_stable_binary_layout_and_eof() {
        let b = binding();
        assert_eq!(b.txid(), &[0x01,0x23,0x45,0x67,0x89,0xab,0xcd,0xef,0x01,0x23,0x45,0x67,0x89,0xab,0xcd,0xef]);
        assert_eq!(b.manifest_digest(), &[0xaa;32]);
        assert_eq!((b.child_pid(),b.worker_pid()),(8123,5432));
        let frame = b.request_frame();
        assert_eq!(frame.len(), 96);
        assert_eq!(&frame[..8], b"RBH1REQ\0");
        assert_eq!(&frame[8..24], &[0x01,0x23,0x45,0x67,0x89,0xab,0xcd,0xef,0x01,0x23,0x45,0x67,0x89,0xab,0xcd,0xef]);
        assert_eq!(&frame[24..56], &[0xaa; 32]);
        assert_eq!(&frame[56..88], &[0x23; 32]);
        assert_eq!(&frame[88..92], &8123u32.to_le_bytes());
        assert_eq!(&frame[92..96], &5432u32.to_le_bytes());
        assert_eq!(Binding::read_request(Cursor::new(frame)).unwrap(), b);
        for n in [0, 1, 7, 8, 95] {
            assert!(Binding::read_request(Cursor::new(&frame[..n])).is_err(), "{n}");
        }
        let mut trailing = frame.to_vec();
        trailing.push(0);
        assert!(Binding::read_request(Cursor::new(trailing)).is_err());
    }

    #[test]
    fn rejects_wrong_frame_kind_malformed_hex_zero_identity_and_invalid_pids() {
        let b = binding();
        assert!(Binding::read_request(Cursor::new(b.ack_frame())).is_err());
        for tx in ["", "0123456789ABCDEF0123456789ABCDEF", "00000000000000000000000000000000"] {
            assert!(Binding::from_hex(tx, &"a".repeat(64), [3;32], 9, 1).is_err(), "{tx}");
        }
        for digest in ["F".repeat(64), "0".repeat(64), "a".repeat(63)] {
            assert!(Binding::from_hex(&"1".repeat(32), &digest, [3;32], 9, 1).is_err(), "{digest}");
        }
        assert!(Binding::from_hex(&"1".repeat(32), &"a".repeat(64), [0;32], 9, 1).is_err());
        for (child, worker) in [(0,9),(9,0),(9,9)] {
            assert!(Binding::from_hex(&"1".repeat(32), &"a".repeat(64), [3;32], child, worker).is_err());
        }
    }

    #[test]
    fn child_binds_verified_pending_digest_and_actual_parent_before_frontend() {
        let b = binding();
        for (child, parent, digest) in [(8124,5432,[0xaa;32]),(8123,5433,[0xaa;32]),(8123,5432,[0xab;32])] {
            assert!(HealthSession::new(b.clone(),child,parent,&digest,FRONTEND).is_err());
        }
        for token in ["", "00112233445566778899AABBCCDDEEFF", "00000000000000000000000000000000"] {
            assert!(HealthSession::new(b.clone(),8123,5432,&[0xaa;32],token).is_err());
        }
    }

    #[test]
    fn frontend_ack_is_only_once_from_exact_health_window_and_embedded_origin() {
        let mut health = session();
        let ack = health.complete(HEALTH_WINDOW, EMBEDDED_INDEX, PROTOCOL, FRONTEND).unwrap();
        assert_eq!(&ack[..8], b"RBH1ACK\0");
        assert!(health.complete(HEALTH_WINDOW, EMBEDDED_INDEX, PROTOCOL, FRONTEND).is_err());
        assert!(binding().accept_ack(Cursor::new(ack), 8123, Some(0)).is_ok());
        let mut index = session();
        assert!(index.complete(HEALTH_WINDOW, EMBEDDED_ROOT, PROTOCOL, FRONTEND).is_ok());
    }

    #[test]
    fn invalid_renderer_proof_fails_closed_and_cannot_be_retried() {
        for (window,url,version,token) in [
            ("main",EMBEDDED_INDEX,PROTOCOL,FRONTEND),
            (HEALTH_WINDOW,"http://127.0.0.1:1420/",PROTOCOL,FRONTEND),
            (HEALTH_WINDOW,"https://tauri.localhost/index.html",PROTOCOL,FRONTEND),
            (HEALTH_WINDOW,"http://tauri.localhost/index.html?override=1",PROTOCOL,FRONTEND),
            (HEALTH_WINDOW,EMBEDDED_INDEX,2,FRONTEND),
            (HEALTH_WINDOW,EMBEDDED_INDEX,PROTOCOL,"00112233445566778899aabbccddee00")
        ] {
            let mut health = session();
            assert!(health.complete(window,url,version,token).is_err());
            assert!(health.complete(HEALTH_WINDOW,EMBEDDED_INDEX,PROTOCOL,FRONTEND).is_err());
        }
    }

    #[test]
    fn worker_needs_one_exact_ack_and_successful_exit_of_exact_spawned_process() {
        let b = binding();
        let ack = b.ack_frame();
        assert!(b.accept_ack(Cursor::new(ack), 8123, Some(0)).is_ok());
        assert!(b.accept_ack(Cursor::new(ack), 8124, Some(0)).is_err());
        assert!(b.accept_ack(Cursor::new(ack), 8123, Some(1)).is_err());
        assert!(b.accept_ack(Cursor::new(ack), 8123, None).is_err());
        assert!(b.accept_ack(Cursor::new(b.request_frame()), 8123, Some(0)).is_err());
        for i in [8, 24, 56, 88, 92] {
            let mut bad = ack;
            bad[i] ^= 1;
            assert!(b.accept_ack(Cursor::new(bad), 8123, Some(0)).is_err());
        }
        let mut duplicated = ack.to_vec();
        duplicated.extend_from_slice(&ack);
        assert!(b.accept_ack(Cursor::new(duplicated), 8123, Some(0)).is_err());
        assert!(b.accept_ack(Cursor::new(&ack[..95]), 8123, Some(0)).is_err());
    }

    #[test]
    fn health_mode_requires_exact_switch_and_distinct_canonical_pipe_handles() {
        use std::ffi::OsStr;
        let check = |args: &[&str]| requested(args.iter().map(OsStr::new));
        assert_eq!(check(&[]).unwrap(), false);
        assert_eq!(check(&["--play"]).unwrap(), false);
        assert_eq!(check(&[HEALTH_ARG]).unwrap(), true);
        for args in [vec![HEALTH_ARG,"--play"],vec!["--play",HEALTH_ARG],vec!["--rebirth-update-health=1"]] {
            assert!(check(&args).is_err());
        }
        assert_eq!(pipe_handles("123","456").unwrap(), (123,456));
        for (read,write) in [("","2"),("0","2"),("1","1"),("+1","2"),("01","2"),("1 ","2")] {
            assert!(pipe_handles(read,write).is_err());
        }
        assert!(pipe_handles(&usize::MAX.to_string(),"2").is_err());
    }
    #[test]
    fn health_environment_never_falls_through_to_normal_startup() {
        let parse = |args: &[&str], r, w| requested_with_handles(args.iter().map(OsStr::new), r, w);
        assert_eq!(REQUEST_HANDLE_ENV,"REBIRTH_HEALTH_REQUEST_HANDLE");
        assert_eq!(ACK_HANDLE_ENV,"REBIRTH_HEALTH_ACK_HANDLE");
        assert_eq!(parse(&["--play"],None,None).unwrap(),None);
        assert_eq!(parse(&[HEALTH_ARG],Some("123"),Some("456")).unwrap(),Some((123,456)));
        for (args,r,w) in [(vec![],Some("123"),None),(vec!["--play"],None,Some("456")), (vec![HEALTH_ARG],Some("123"),None), (vec![HEALTH_ARG],None,None), (vec!["--REBIRTH-UPDATE-HEALTH"],None,None), (vec![HEALTH_ARG,"--play"],Some("123"),Some("456"))] {
            assert!(parse(&args,r,w).is_err(),"{args:?}");
        }
    }

}
