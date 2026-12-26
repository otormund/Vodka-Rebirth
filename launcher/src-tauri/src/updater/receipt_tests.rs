use super::*;
use Slot::*;
use Member::*;
use Step::*;
const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const EMPTY: Pair<'static> = Pair { manifest: Absent, signature: Absent };
const O: Pair<'static> = Pair { manifest: Exact(OLD), signature: Exact(OLD) };
const N: Pair<'static> = Pair { manifest: Exact(NEW), signature: Exact(NEW) };
fn pair<'a>(manifest: Slot<'a>, signature: Slot<'a>) -> Pair<'a> { Pair { manifest, signature } }
fn snapshot<'a>(current: Pair<'a>, staged: Pair<'a>, previous: Pair<'a>) -> Snapshot<'a> {
    Snapshot { current, staged, previous }
}

#[test]
fn committed_receipt_switch_recovers_at_each_held_file_move_without_replacing_a_file() {
    let states = [
        (snapshot(O,N,EMPTY),MoveCurrentToBackup(Manifest)),
        (snapshot(pair(Absent,Exact(OLD)),N,pair(Exact(OLD),Absent)),MoveCurrentToBackup(Signature)),
        (snapshot(EMPTY,N,O),MoveStageToCurrent(Manifest)),
        (snapshot(pair(Exact(NEW),Absent),pair(Absent,Exact(NEW)),O),MoveStageToCurrent(Signature)),
        (snapshot(N,EMPTY,O),Complete),
    ];
    for (state,step) in states {
        assert_eq!(reconcile(Terminal::Committed,Some(OLD),NEW,state).unwrap(),step);
    }
}

#[test]
fn initial_commit_never_overwrites_a_current_receipt_and_rollback_does_not_publish() {
    assert_eq!(reconcile(Terminal::Committed,None,NEW,snapshot(EMPTY,N,EMPTY)).unwrap(),MoveStageToCurrent(Manifest));
    assert_eq!(reconcile(Terminal::Committed,None,NEW,snapshot(pair(Exact(NEW),Absent),pair(Absent,Exact(NEW)),EMPTY)).unwrap(),MoveStageToCurrent(Signature));
    assert_eq!(reconcile(Terminal::Committed,None,NEW,snapshot(N,EMPTY,EMPTY)).unwrap(),Complete);
    // PREPARED already flushed both candidate receipt files; rollback never
    // changes either current member and retains the exact pending evidence.
    assert_eq!(reconcile(Terminal::RolledBack,None,NEW,snapshot(EMPTY,N,EMPTY)).unwrap(),Complete);
    assert_eq!(reconcile(Terminal::RolledBack,Some(OLD),NEW,snapshot(O,N,EMPTY)).unwrap(),Complete);
}

#[test]
fn every_unknown_duplicate_partial_or_unmatched_snapshot_fails_closed() {
    // Exhaustive per-file state space: absent, exact old/new, an otherwise
    // authenticated but unrelated digest, and unverified/incomplete bytes.
    let slots=[Absent,Exact(OLD),Exact(NEW),Exact(OTHER),Unverified];
    let pairs: Vec<_>=slots.into_iter().flat_map(|a| slots.into_iter().map(move |b|pair(a,b))).collect();
    let mut accepted=[0usize;4];
    for &current in &pairs { for &staged in &pairs { for &previous in &pairs {
        let state=snapshot(current,staged,previous);
        let outcomes=[
            reconcile(Terminal::Committed,Some(OLD),NEW,state),
            reconcile(Terminal::Committed,None,NEW,state),
            reconcile(Terminal::RolledBack,Some(OLD),NEW,state),
            reconcile(Terminal::RolledBack,None,NEW,state),
        ];
        for (i,result) in outcomes.into_iter().enumerate() {
            let allowed = match i {
                0 => [
                    snapshot(O,N,EMPTY),
                    snapshot(pair(Absent,Exact(OLD)),N,pair(Exact(OLD),Absent)),
                    snapshot(EMPTY,N,O),
                    snapshot(pair(Exact(NEW),Absent),pair(Absent,Exact(NEW)),O),
                    snapshot(N,EMPTY,O),
                ].contains(&state),
                1 => [snapshot(EMPTY,N,EMPTY),snapshot(pair(Exact(NEW),Absent),pair(Absent,Exact(NEW)),EMPTY),snapshot(N,EMPTY,EMPTY)].contains(&state),
                2 => state==snapshot(O,N,EMPTY),
                3 => state==snapshot(EMPTY,N,EMPTY),
                _ => unreachable!(),
            };
            assert_eq!(result.is_ok(),allowed,"case {i}: {state:?}");
            if allowed { accepted[i]+=1; }
        }
    }}}
    assert_eq!(accepted,[5,3,1,1]);
    let fresh=snapshot(EMPTY,N,EMPTY);
    for candidate in ["dev", "ABC", "", OLD] {
        assert!(reconcile(Terminal::Committed,Some(OLD),candidate,fresh).is_err());
    }
    assert!(reconcile(Terminal::Committed,Some("bad"),NEW,fresh).is_err());
}

#[cfg(windows)]
mod publication {
    use super::*;
    use crate::updater::paired_tx::tests::Fixture;
    use crate::updater::signed::{MANIFEST_NAME, SIGNATURE_NAME};

    fn assert_receipt(dir: &Path, raw: &[u8], sig: &[u8]) {
        assert_eq!(fs::read(dir.join(MANIFEST_NAME)).unwrap(), raw);
        assert_eq!(fs::read(dir.join(SIGNATURE_NAME)).unwrap(), sig);
        assert_eq!(fs::read_dir(dir).unwrap().count(),2);
    }
    fn empty(dir: &Path) { assert_eq!(fs::read_dir(dir).unwrap().count(),0); }

    #[test]
    fn filesystem_receipt_switch_survives_each_interrupted_move_and_is_idempotent() {
        for cut in 1..=4 {
            let fixture=Fixture::new();
            let mut engine=fixture.prepare().unwrap();
            let current=fixture.base.join(CURRENT_RECEIPT);
            assert!(engine.with_terminal_receipt(publish).is_err());
            assert_receipt(&current,&fixture.old.raw,&fixture.old.sig);
            engine.apply(|_|Ok(())).unwrap();
            assert!(engine.with_terminal_receipt(publish).is_err());
            engine.commit(&engine.health_ack_fixture(),|_|Ok(())).unwrap();
            let mut moved=0;
            let error=engine.with_terminal_receipt(|layout,terminal|publish_with_hook(layout,terminal,|_|{
                moved+=1;
                if moved==cut { bail!("fixture receipt interruption") }
                Ok(())
            })).unwrap_err();
            assert!(error.to_string().contains("fixture receipt interruption"));
            assert_eq!(moved,cut);
            fixture.assert_candidate();
            drop(engine);

            let mut resumed=fixture.resume().unwrap();
            let token=resumed.with_terminal_receipt(publish).unwrap();
            resumed.with_terminal_receipt(|layout,terminal|{
                assert!(token.matches(terminal.txid(),Terminal::Committed,Some(&fixture.new.receipt.digest)));
                confirm_published(layout,terminal,&token)
            }).unwrap();
            assert_receipt(&current,&fixture.new.raw,&fixture.new.sig);
            assert_receipt(&fixture.active().join(PREVIOUS_RECEIPT),&fixture.old.raw,&fixture.old.sig);
            empty(&fixture.active().join(STAGED_RECEIPT));
            resumed.with_terminal_receipt(|layout,terminal|publish_with_hook(layout,terminal,|_|panic!("terminal publication moved again"))).unwrap();
            fixture.assert_candidate();
        }
    }

    #[test]
    fn fresh_commit_and_rollback_have_no_prior_receipt_to_publish_or_replace() {
        for commit in [false,true] {
            let fixture=Fixture::fresh();
            let mut engine=fixture.prepare().unwrap();
            engine.apply(|_|Ok(())).unwrap();
            if commit { engine.commit(&engine.health_ack_fixture(),|_|Ok(())).unwrap(); }
            else { engine.recover(|_|Ok(())).unwrap(); }
            let current=fixture.base.join(CURRENT_RECEIPT);
            assert!(!current.exists());
            let token=engine.with_terminal_receipt(publish).unwrap();
            engine.with_terminal_receipt(|layout,terminal|confirm_published(layout,terminal,&token)).unwrap();
            empty(&fixture.active().join(PREVIOUS_RECEIPT));
            if commit {
                assert_receipt(&current,&fixture.new.raw,&fixture.new.sig);
                empty(&fixture.active().join(STAGED_RECEIPT));
                fixture.assert_candidate();
            } else {
                assert!(!current.exists());
                assert!(!fixture.root().join("vodka.exe").exists());
                assert_receipt(&fixture.active().join(STAGED_RECEIPT),&fixture.new.raw,&fixture.new.sig);
                fixture.assert_unrelated();
            }
        }
    }

    #[test]
    fn fresh_publication_resumes_both_possible_file_move_interruptions() {
        for cut in 1..=2 {
            let fixture=Fixture::fresh();
            let mut engine=fixture.prepare().unwrap();
            engine.apply(|_|Ok(())).unwrap();
            engine.commit(&engine.health_ack_fixture(),|_|Ok(())).unwrap();
            let mut moved=0;
            assert!(engine.with_terminal_receipt(|layout,terminal|publish_with_hook(layout,terminal,|_|{
                moved+=1;
                if moved==cut { bail!("fresh receipt interruption") }
                Ok(())
            })).is_err());
            assert_eq!(moved,cut);
            drop(engine);
            let mut engine=fixture.resume().unwrap();
            let token=engine.with_terminal_receipt(publish).unwrap();
            engine.with_terminal_receipt(|layout,terminal|confirm_published(layout,terminal,&token)).unwrap();
            assert_receipt(&fixture.base.join(CURRENT_RECEIPT),&fixture.new.raw,&fixture.new.sig);
            empty(&fixture.active().join(PREVIOUS_RECEIPT));
            empty(&fixture.active().join(STAGED_RECEIPT));
            fixture.assert_candidate();
        }
    }

    #[test]
    fn installed_rollback_keeps_old_receipt_and_never_moves_candidate_receipt() {
        let fixture=Fixture::new();
        let mut engine=fixture.prepare().unwrap();
        engine.apply(|_|Ok(())).unwrap();
        engine.recover(|_|Ok(())).unwrap();
        let token=engine.with_terminal_receipt(|layout,terminal|publish_with_hook(layout,terminal,|_|panic!("rollback receipt moved"))).unwrap();
        engine.with_terminal_receipt(|layout,terminal|{
            assert!(token.matches(terminal.txid(),Terminal::RolledBack,Some(&fixture.old.receipt.digest)));
            assert!(!token.matches("another-transaction",Terminal::RolledBack,Some(&fixture.old.receipt.digest)));
            confirm_published(layout,terminal,&token)
        }).unwrap();
        assert_receipt(&fixture.base.join(CURRENT_RECEIPT),&fixture.old.raw,&fixture.old.sig);
        empty(&fixture.active().join(PREVIOUS_RECEIPT));
        assert_receipt(&fixture.active().join(STAGED_RECEIPT),&fixture.new.raw,&fixture.new.sig);
        fixture.assert_previous();
    }
    #[test]
    fn publication_refuses_unknown_extra_linked_or_changed_receipt_before_moving_any_member() {
        let fixture=Fixture::new();
        let mut engine=fixture.prepare().unwrap();
        engine.apply(|_|Ok(())).unwrap();
        engine.commit(&engine.health_ack_fixture(),|_|Ok(())).unwrap();
        let current=fixture.base.join(CURRENT_RECEIPT);
        let extra=current.join("note.txt");
        fs::write(&extra,b"unrelated retained fixture").unwrap();
        assert!(engine.with_terminal_receipt(publish).is_err());
        assert_eq!(fs::read(&extra).unwrap(),b"unrelated retained fixture");
        fs::remove_file(&extra).unwrap();
        assert_receipt(&current,&fixture.old.raw,&fixture.old.sig);
        empty(&fixture.active().join(PREVIOUS_RECEIPT));

        let alias=fixture.base.join("receipt-link");
        fs::hard_link(current.join(MANIFEST_NAME),&alias).unwrap();
        assert!(engine.with_terminal_receipt(publish).is_err());
        assert_eq!(fs::read(&alias).unwrap(),fixture.old.raw);
        fs::remove_file(alias).unwrap();
        assert_receipt(&current,&fixture.old.raw,&fixture.old.sig);

        let staged=fixture.active().join(STAGED_RECEIPT);
        fs::write(staged.join(SIGNATURE_NAME),b"changed fixture").unwrap();
        assert!(engine.with_terminal_receipt(publish).is_err());
        assert_receipt(&current,&fixture.old.raw,&fixture.old.sig);
        empty(&fixture.active().join(PREVIOUS_RECEIPT));
        assert_eq!(fs::read(staged.join(SIGNATURE_NAME)).unwrap(),b"changed fixture");
        fixture.assert_candidate();
    }
}
