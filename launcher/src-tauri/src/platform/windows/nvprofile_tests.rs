use super::*;
use std::cell::Cell;

fn fixture(kind: Action, prior: Option<u32>, apps: u32) -> Observed {
    Observed { action: kind, profile: "larp".into(), applications: apps,
        predefined: false, application: Some("vodka.exe".into()),
        prior: prior.map(|value| Previous {value,kind:0,location:0,predefined:false}) }
}
fn reviewed(observed: Observed)->Plan{
    Plan::new(r"C:\Users\Owner\AppData\Local\app.otormund.vodkarebirth\install\vodka.exe",
        "abcdef123456-20261226010101",observed).unwrap()
}
#[test]
fn original_bit_or_preserves_every_other_bit_and_creates_mapping_only_when_required(){
    let p=reviewed(fixture(Action::ExistingApplication,Some(0x0123_4567),2));
    assert_eq!(p.after,0x4123_4567);
    assert!(p.needs_change());
    assert_eq!(p.observed.applications,2);
    let done=reviewed(fixture(Action::ExistingApplication,Some(0x4123_4567),1));
    assert!(!done.needs_change());
    assert!(reviewed(fixture(Action::AddApplication,Some(0x4000_0000),3)).needs_change());
    assert!(reviewed(fixture(Action::CreateProfile,None,0)).needs_change());
    let mut wrong=fixture(Action::ExistingApplication,Some(1),1);
    wrong.prior.as_mut().unwrap().kind=1;
    assert!(Plan::new("vodka.exe","abcdef123456-20261226010101",wrong).is_err());
}
#[test]
fn exact_preview_hash_binds_observed_association_prior_and_pair_and_refuses_stale_without_writing(){
    let p=reviewed(fixture(Action::ExistingApplication,Some(0x20),1));
    let fingerprint=p.fingerprint().unwrap();
    let writes=Cell::new(0);
    let mut changed=p.clone();
    changed.observed.applications=2;
    assert_eq!(guarded_change(&fingerprint,&changed,||{writes.set(1);Outcome::applied()} ).unwrap().status,"stale");
    changed=p.clone();changed.observed.profile="other".into();
    assert_eq!(guarded_change(&fingerprint,&changed,||panic!("wrong profile")).unwrap().status,"stale");
    changed=p.clone();changed.observed.prior.as_mut().unwrap().value=0x21;
    assert_eq!(guarded_change(&fingerprint,&changed,||panic!("changed prior")).unwrap().status,"stale");
    changed=p.clone();changed.build_id="abcdef123456-20261226010102".into();
    assert_eq!(guarded_change(&fingerprint,&changed,||panic!("changed build")).unwrap().status,"stale");
    assert_eq!(writes.get(),0);
    let already=reviewed(fixture(Action::ExistingApplication,Some(BIT),1));
    assert_eq!(guarded_change(&already.fingerprint().unwrap(),&already,||panic!("unchanged no write")).unwrap().status,"alreadySet");
    assert_eq!(guarded_change(&fingerprint,&p,||{writes.set(1);Outcome::applied()}).unwrap().status,"applied");
    assert_eq!(writes.get(),1);
}
#[test]
fn exact_privilege_and_save_verification_outcomes_are_not_success(){
    let denied=Outcome::driver_error("NvAPI_DRS_SetSetting",-137,false);
    assert_eq!(denied.status,"administratorRequired");
    assert_eq!(denied.code,Some(-137));
    let failed=Outcome::driver_error("NvAPI_DRS_SaveSettings",-1,true);
    assert_eq!(failed.status,"verifyUnknown");
    let failed=Outcome::driver_error("NvAPI_DRS_GetSetting",-1,false);
    assert_eq!(failed.status,"failed");
}
#[test]
fn issued_token_single_use_and_expiration(){
    let mut slot=None;
    let old=Instant::now()-TOKEN_TTL;
    remember(&mut slot,"a".repeat(64),"b".repeat(64),old);
    assert!(take(&mut slot,&"a".repeat(64),Instant::now()).is_none());
    remember(&mut slot,"a".repeat(64),"b".repeat(64),Instant::now());
    assert!(take(&mut slot,&"c".repeat(64),Instant::now()).is_none());
    assert_eq!(take(&mut slot,&"a".repeat(64),Instant::now()).as_deref(),Some("b".repeat(64).as_str()));
    assert!(take(&mut slot,&"a".repeat(64),Instant::now()).is_none());
}