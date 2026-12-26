//! Strict local QA receipt grammar. No signature or public release authority:
//! the owner-approved source-build recipe creates these exact compact ASCII
//! bytes for one dev pair. Caller independently verifies and pins all files.
use anyhow::{Context, Result, ensure};

pub const RECEIPT_LIMIT: u64 = 512 * 1024;
const EXE_LIMIT: u64 = 128 * 1024 * 1024;
const SHADER_LIMIT: u64 = 16 * 1024 * 1024;
const TOTAL_LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Debug,PartialEq,Eq)]
pub struct FileDigest { pub path:String, pub size:u64, pub sha256:String }
#[derive(Debug,PartialEq,Eq)]
pub struct Receipt { pub qa_id:String, pub source_state_sha256:String, pub files:Vec<FileDigest> }

fn lower_hex(text:&str,len:usize)->bool {
    text.len()==len && text.bytes().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn valid_qa_id(id:&str)->bool {
    id.strip_prefix("qa-").and_then(|id|id.split_once('-')).is_some_and(|(commit,date)|
        lower_hex(commit,12) && date.len()==14 && date.bytes().all(|b|b.is_ascii_digit()))
}

fn allowed_path(path:&str)->bool {
    if matches!(path,"vodka.exe"|"vodka-rebirth-launcher.exe"|"shader-replace/nvidia-od/191ecaed66eea3b1.compute.dxil"){return true;}
    let Some(name)=path.strip_prefix("shader-replace/") else{return false;};
    let Some((stem,ext))=name.rsplit_once('.') else{return false;};
    let Some((hash,stage))=stem.split_once('.') else{return false;};
    lower_hex(hash,16) && matches!(stage,"compute"|"pixel"|"vertex"|"mesh")
        && matches!(ext,"dxil"|"views"|"interface"|"cbvs"|"srvs"|"tsrvs"|"tuavs")
}

struct Cursor<'a> { rest:&'a str }
impl<'a> Cursor<'a> {
    fn take(&mut self,exact:&str)->Result<()> {
        self.rest=self.rest.strip_prefix(exact).context("Invalid local QA receipt grammar")?;
        Ok(())
    }
    fn string(&mut self,limit:usize)->Result<&'a str> {
        self.take("\"")?;
        let end=self.rest.find('"').context("Unterminated local QA receipt field")?;
        ensure!(end<=limit,"Local QA receipt field too long");
        let value=&self.rest[..end];
        ensure!(value.bytes().all(|b|b.is_ascii() && !b.is_ascii_control() && b!=b'\\'),
            "Unsafe local QA receipt string");
        self.rest=&self.rest[end+1..];
        Ok(value)
    }
    fn number(&mut self)->Result<u64> {
        let len=self.rest.bytes().take_while(|b|b.is_ascii_digit()).count();
        ensure!((1..=10).contains(&len) && !self.rest.starts_with('0'),"Invalid local QA file size");
        let n=self.rest[..len].parse::<u64>()?;
        self.rest=&self.rest[len..];
        Ok(n)
    }
}

/// The writer emits one canonical field order, no whitespace/escaping, and
/// exactly one terminal LF. Do not accept arbitrary JSON, duplicate fields
/// or an inventory supplied by a caller rather than the compiled source.
pub fn parse_receipt(raw:&[u8], expected_qa_id:&str, expected_paths:&[String])->Result<Receipt> {
    ensure!((1..=RECEIPT_LIMIT).contains(&(raw.len() as u64)) && raw.is_ascii(),"Invalid local QA receipt length or encoding");
    ensure!(valid_qa_id(expected_qa_id),"Invalid compiled local QA identity");
    ensure!((3..=4096).contains(&expected_paths.len()) && expected_paths.windows(2).all(|w|w[0]<w[1])
        && expected_paths.iter().all(|p|allowed_path(p)) && expected_paths.iter().any(|p|p=="vodka.exe")
        && expected_paths.iter().any(|p|p=="vodka-rebirth-launcher.exe"),"Invalid expected local QA inventory");
    let mut c=Cursor{rest:std::str::from_utf8(raw)?};
    c.take(r#"{"schema":1,"kind":"rebirth-local-qa","qa_id":"#)?;
    let qa_id=c.string(64)?;
    ensure!(qa_id==expected_qa_id,"Local QA receipt belongs to another build");
    c.take(r#","build_id":"dev","source_state_sha256":"#)?;
    let source_state_sha256=c.string(64)?;
    ensure!(lower_hex(source_state_sha256,64),"Invalid local QA source state");
    c.take(r#","files":["#)?;
    let mut files=Vec::with_capacity(expected_paths.len());
    let mut total=0u64;
    for (index,expected) in expected_paths.iter().enumerate() {
        if index!=0 {c.take(",")?;}
        c.take(r#"{"path":"#)?;
        let path=c.string(256)?;
        ensure!(path==expected && allowed_path(path),"Unexpected, duplicate or unordered local QA member");
        c.take(r#","size":"#)?;
        let size=c.number()?;
        let limit=if path.starts_with("shader-replace/"){SHADER_LIMIT}else{EXE_LIMIT};
        total=total.checked_add(size).context("Local QA receipt size overflow")?;
        ensure!(size<=limit && total<=TOTAL_LIMIT,"Local QA member or total exceeds limit");
        c.take(r#","sha256":"#)?;
        let sha256=c.string(64)?;
        ensure!(lower_hex(sha256,64),"Invalid local QA member SHA-256");
        c.take("}")?;
        files.push(FileDigest{path:path.to_owned(),size,sha256:sha256.to_owned()});
    }
    c.take("]}\n")?;
    ensure!(c.rest.is_empty(),"Unexpected trailing local QA receipt data");
    Ok(Receipt{qa_id:qa_id.to_owned(),source_state_sha256:source_state_sha256.to_owned(),files})
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID:&str="qa-abcdef123456-20261225000000";
    fn paths()->Vec<String>{
        ["shader-replace/0123456789abcdef.compute.dxil","shader-replace/nvidia-od/191ecaed66eea3b1.compute.dxil",
            "vodka-rebirth-launcher.exe","vodka.exe"].into_iter().map(str::to_owned).collect()
    }
    fn bytes(paths:&[String])->String {
        let files=paths.iter().map(|p|format!(r#"{{"path":"{p}","size":1,"sha256":"{}"}}"#,"a".repeat(64))).collect::<Vec<_>>().join(",");
        format!(r#"{{"schema":1,"kind":"rebirth-local-qa","qa_id":"{ID}","build_id":"dev","source_state_sha256":"{}","files":[{files}]}}"#,"b".repeat(64))+"\n"
    }
    #[test]
    fn canonical_qa_receipt_binds_identity_inventory_and_source() {
        let paths=paths();
        let raw=bytes(&paths);
        let receipt=parse_receipt(raw.as_bytes(),ID,&paths).unwrap();
        assert_eq!(receipt.qa_id,ID);assert_eq!(receipt.source_state_sha256,"b".repeat(64));
        assert_eq!(receipt.files.iter().map(|f|f.path.clone()).collect::<Vec<_>>(),paths);
        assert!(parse_receipt(raw.as_bytes(),"qa-abcdef123457-20261225000000",&paths).is_err());
    }
    #[test]
    fn malformed_unknown_duplicate_or_unbounded_qa_receipts_fail_closed() {
        let paths=paths();let raw=bytes(&paths);
        for bad in [
            raw.trim_end().to_owned(),raw.replace("\"schema\":1","\"schema\":1,\"schema\":1"),
            raw.replace("\"build_id\":\"dev\"","\"build_id\":\"release\""),
            raw.replace("\"size\":1","\"size\":0"),raw.replace("\"size\":1","\"size\":01"),
            raw.replace("\"size\":1","\"size\":268435456"),raw.replace("vodka.exe","../vodka.exe"),
            raw.replace("vodka.exe","vodka-rebirth-launcher.exe"),raw.replace("vodka.exe","vodka.exe:stream"),
            raw.replace(&"a".repeat(64),&"A".repeat(64)),format!("{raw}junk"),
        ] {assert!(parse_receipt(bad.as_bytes(),ID,&paths).is_err(),"{bad}");}
        let mut reordered=paths.clone();reordered.swap(0,1);
        assert!(parse_receipt(raw.as_bytes(),ID,&reordered).is_err());
        assert!(parse_receipt(bytes(&reordered).as_bytes(),ID,&paths).is_err());
        let mut missing=paths.clone();missing.remove(0);
        assert!(parse_receipt(bytes(&missing).as_bytes(),ID,&paths).is_err());
        for id in ["dev","qa-ABCDEF123456-20261225000000","qa-abcdef123456-20261225","qa-abcdef123456-2026122500000x"] {
            assert!(!valid_qa_id(id));
        }
    }
}
