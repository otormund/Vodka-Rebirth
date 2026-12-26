//! Private Windows updater worker transport and orchestrated handoff.
//! Only the authenticated bootstrap/current release may invoke these paths;
//! there is no arbitrary executable command or public worker IPC.
use super::*;
use super::health_wire::{self, Binding, REQUEST_HANDLE_ENV, ACK_HANDLE_ENV};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io::Cursor,
    os::windows::{ffi::OsStrExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
    time::Instant,
    os::windows::ffi::OsStringExt,
};
use windows::{
    core::{PCWSTR, PWSTR, HRESULT},
    Win32::{
        Foundation::{HANDLE, DUPLICATE_SAME_ACCESS, DUPLICATE_HANDLE_OPTIONS, DuplicateHandle, GetHandleInformation,
            HANDLE_FLAG_INHERIT, HANDLE_FLAG_PROTECT_FROM_CLOSE, HANDLE_FLAGS, SetHandleInformation,
            ERROR_BROKEN_PIPE, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::{GetFileType,FILE_TYPE_PIPE,FILE_TYPE_DISK},
        System::{
            Pipes::{CreatePipe, PeekNamedPipe},
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
            Threading::{CreateProcessW, GetCurrentProcess, GetExitCodeProcess, GetProcessId, WaitForSingleObject,
                InitializeProcThreadAttributeList, UpdateProcThreadAttribute, DeleteProcThreadAttributeList,
                LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTUPINFOEXW, PROCESS_INFORMATION,
                EXTENDED_STARTUPINFO_PRESENT, CREATE_UNICODE_ENVIRONMENT, CREATE_NO_WINDOW, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                STARTUPINFOW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32},
        },
    },
};

struct ProcessHandle { handle: OwnedHandle, pid: u32 }
impl ProcessHandle {
    fn raw(&self) -> HANDLE { HANDLE(self.handle.as_raw_handle()) }
    fn verify_pid(&self) -> Result<u32> {
        // SAFETY: retained PROCESS handle (not a fresh open by numerical PID).
        let actual = unsafe { GetProcessId(self.raw()) };
        ensure!(actual != 0 && actual == self.pid, "Private worker process identity changed");
        Ok(actual)
    }
    fn wait_exit(&self, timeout: Duration) -> Result<Option<u32>> {
        self.verify_pid()?;
        let ms = if timeout.is_zero() { 0 } else { timeout.as_nanos().div_ceil(1_000_000).min((u32::MAX - 1) as u128) as u32 };
        // SAFETY: exact retained PROCESS handle; finite wait, no termination.
        match unsafe { WaitForSingleObject(self.raw(), ms) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut exit = 0;
                // A signaled process is known to have exited, even if its
                // exit code numerically equals STILL_ACTIVE (259).
                unsafe { GetExitCodeProcess(self.raw(), &mut exit)?; }
                Ok(Some(exit))
            }
            _ => Err(windows::core::Error::from_win32()).context("Cannot wait for private worker process"),
        }
    }
}

pub(super) struct VerifiedHealth { binding: Binding }
impl VerifiedHealth {
    pub(super) fn txid(&self) -> String { self.binding.txid().iter().map(|b| format!("{b:02x}")).collect() }
    pub(super) fn digest(&self) -> String { self.binding.manifest_digest().iter().map(|b| format!("{b:02x}")).collect() }
}
struct Probe { process: ProcessHandle, request: Option<File>, ack: File }
impl Probe {
    fn await_health(&mut self, txid: &str, digest: &str, timeout: Duration) -> Result<VerifiedHealth> {
        let deadline = Instant::now().checked_add(timeout).context("Invalid private health deadline")?;
        let mut nonce = [0u8; 32];
        SystemRandom::new().fill(&mut nonce).map_err(|_| anyhow!("Cannot create private health challenge"))?;
        let binding = Binding::from_hex(txid,digest,nonce,self.process.verify_pid()?,std::process::id())
            .map_err(anyhow::Error::msg)?;
        let mut request = self.request.take().context("Private health request already sent")?;
        // Exactly 96 bytes, below our 4096-byte empty pipe buffer. Drop the
        // writer for EOF before waiting for the candidate's private ACK.
        request.write_all(&binding.request_frame())?;
        drop(request);
        let ack = read_to_eof(&mut self.ack, health_wire::FRAME_LEN, deadline)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        let exit = self.process.wait_exit(remaining)?.context("Health candidate is still running; do not rollback or commit")?;
        ensure!(Instant::now() <= deadline, "Private health deadline expired");
        binding.accept_ack(Cursor::new(ack),self.process.verify_pid()?,Some(exit as i32))
            .map_err(anyhow::Error::msg)?;
        Ok(VerifiedHealth { binding })
    }
}

fn pipe() -> Result<(File, File)> {
    let mut read = HANDLE::default();
    let mut write = HANDLE::default();
    // SAFETY: initialized writable HANDLEs. NULL security attributes make
    // both original endpoints non-inheritable. Only explicit duplicates
    // below will be inheritable.
    unsafe { CreatePipe(&mut read, &mut write, None, 4096)?; }
    // SAFETY: CreatePipe success transferred two distinct owned handles.
    Ok(unsafe { (File::from_raw_handle(read.0),File::from_raw_handle(write.0)) })
}
fn inheritable(file: &File) -> Result<OwnedHandle> {
    duplicate_for_child(HANDLE(file.as_raw_handle()))
}
fn duplicate_for_child(source: HANDLE) -> Result<OwnedHandle> {
    let mut duplicate = HANDLE::default();
    // SAFETY: caller holds source. DuplicateHandle creates an independent
    // real inheritable handle in the current process.
    unsafe {
        let current = GetCurrentProcess();
        DuplicateHandle(current, source, current, &mut duplicate, 0, true, DUPLICATE_SAME_ACCESS)?;
        Ok(OwnedHandle::from_raw_handle(duplicate.0))
    }
}
fn available(file: &File) -> Result<Option<u32>> {
    let mut count = 0;
    // SAFETY: sole reader of this exact anonymous pipe; PeekNamedPipe
    // queries available bytes without blocking on a missing writer frame.
    match unsafe { PeekNamedPipe(HANDLE(file.as_raw_handle()),None,0,None,Some(&mut count),None) } {
        Ok(()) => Ok(Some(count)),
        Err(error) if error.code() == HRESULT::from_win32(ERROR_BROKEN_PIPE.0) => Ok(None),
        Err(error) => Err(error).context("Cannot inspect private worker pipe"),
    }
}
fn broken_pipe(file: &File) -> Result<bool> { Ok(available(file)?.is_none()) }
fn read_to_eof(file: &mut File, limit: usize, deadline: Instant) -> Result<Vec<u8>> {
    ensure!(limit > 0 && limit <= 4096, "Invalid private frame limit");
    let mut bytes = Vec::with_capacity(limit);
    loop {
        ensure!(Instant::now() <= deadline, "Private worker pipe deadline expired");
        match available(file)? {
            None => return Ok(bytes),
            Some(count) if count > 0 => {
                let count = count as usize;
                ensure!(count <= limit - bytes.len(), "Private worker frame has trailing bytes");
                let start = bytes.len();
                bytes.resize(start + count, 0);
                // Peek proved bytes available and there is one reader;
                // neither the writer nor another reader can consume them.
                file.read_exact(&mut bytes[start..])?;
            }
            Some(_) => {
                let delay = deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(10));
                std::thread::sleep(delay);
            }
        }
    }
}

/// Private worker child creation with a single PROC_THREAD_ATTRIBUTE_HANDLE_LIST.
/// No inherited logger, user token, unrelated directory handle or STDIO pipe.
struct Attributes { _storage: Vec<usize>, raw: LPPROC_THREAD_ATTRIBUTE_LIST }
impl Attributes {
    fn new(handles: &[HANDLE]) -> Result<Self> {
        ensure!(!handles.is_empty() && handles.len() <= 16, "Invalid explicit worker handle list");
        let mut unique = BTreeSet::new();
        for handle in handles {
            let mut flags=0u32;
            // SAFETY: validated owned duplicate handle, live through spawn.
            unsafe { GetHandleInformation(*handle, &mut flags)?; }
            ensure!(flags & HANDLE_FLAG_INHERIT.0 != 0 && unique.insert(handle.0 as usize),
                "Worker handle list requires distinct inheritable duplicates");
        }
        let mut size=0usize;
        // SAFETY: documented first size query with NULL list.
        let query=unsafe { InitializeProcThreadAttributeList(None,1,None,&mut size) };
        ensure!(query.is_err_and(|e| e.code()==HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0))
            && size>0 && size<=65536, "Cannot size private worker attribute list");
        let mut storage=vec![0usize; size.div_ceil(size_of::<usize>())];
        let raw=LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());
        // SAFETY: aligned storage of the required size remains owned by Self.
        unsafe { InitializeProcThreadAttributeList(Some(raw),1,None,&mut size)?; }
        let attributes= Self { _storage:storage, raw };
        // SAFETY: initialized list; live contiguous HANDLE array remains
        // borrowed through CreateProcessW. No implicit inherited handles.
        unsafe { UpdateProcThreadAttribute(raw,0,PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            Some(handles.as_ptr().cast()),std::mem::size_of_val(handles),None,None)?; }
        Ok(attributes)
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: exactly once for our initialized live attribute list.
        unsafe { DeleteProcThreadAttributeList(self.raw); }
    }
}

fn quoted_arg(output: &mut Vec<u16>, arg: &OsStr) -> Result<()> {
    let wide: Vec<_> = arg.encode_wide().collect();
    ensure!(!wide.contains(&0), "NUL in private worker argument");
    output.push(b'"' as u16);
    let mut slashes = 0;
    for c in wide {
        if c == b'\\' as u16 { slashes+=1; continue; }
        if c == b'"' as u16 {
            output.extend(std::iter::repeat_n(b'\\' as u16, slashes*2+1));
        } else {
            output.extend(std::iter::repeat_n(b'\\' as u16, slashes));
        }
        slashes=0;
        output.push(c);
    }
    output.extend(std::iter::repeat_n(b'\\' as u16, slashes*2));
    output.push(b'"' as u16);
    Ok(())
}
fn terminated(value: &OsStr) -> Result<Vec<u16>> {
    let mut wide:Vec<_>=value.encode_wide().collect();
    ensure!(!wide.contains(&0),"NUL in private worker path");
    wide.push(0); Ok(wide)
}

/// Child-only environment. Do not inherit launcher/game flags, PATH from
/// the user, credentials, or other private worker pipe variables. Only
/// fixed Windows essentials and explicit REBIRTH_* protocol markers.
fn environment(extra:&[(OsString,OsString)]) -> Result<Vec<u16>> {
    let mut vars=BTreeMap::<String,OsString>::new();
    for key in ["SYSTEMROOT","WINDIR","SYSTEMDRIVE","COMSPEC","TEMP","TMP","LOCALAPPDATA","APPDATA",
        "USERPROFILE","HOMEDRIVE","HOMEPATH","USERNAME","USERDOMAIN","PROGRAMDATA","PROGRAMFILES",
        "PROGRAMFILES(X86)","PROGRAMW6432","COMPUTERNAME","NUMBER_OF_PROCESSORS"] {
        if let Some(value)=std::env::var_os(key) { vars.insert(key.to_owned(),value); }
    }
    let root=PathBuf::from(vars.get("SYSTEMROOT").context("Windows SystemRoot missing from private worker environment")?);
    ensure!(root.is_absolute() && !root.as_os_str().to_string_lossy().contains(';'),"Invalid Windows SystemRoot");
    let mut path=root.join("System32").into_os_string(); path.push(";");path.push(root.as_os_str());
    vars.insert("PATH".to_owned(),path);
    for (key,value) in extra {
        let key=key.to_str().context("Invalid private worker environment name")?;
        ensure!(key.starts_with("REBIRTH_") && key.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c==b'_')
            && !vars.contains_key(key),"Unknown or duplicate private worker environment marker");
        vars.insert(key.to_owned(),value.clone());
    }
    let mut block=Vec::new();
    for (key,value) in vars {
        let value:Vec<_>=value.encode_wide().collect();
        ensure!(!value.contains(&0),"NUL in private worker environment");
        block.extend(key.encode_utf16());block.push(b'=' as u16);block.extend(value);block.push(0);
    }
    block.push(0);
    ensure!(block.len()<=32767,"Private worker environment exceeds limit");
    Ok(block)
}
fn spawn_child(exe:&Path, args:&[OsString], extra_env:&[(OsString,OsString)], handles:&[HANDLE]) -> Result<ProcessHandle> {
    ensure!(exe.is_absolute() && exe.file_name().is_some(),"Private worker requires an exact executable path");
    crate::rebirth::check(exe)?;
    let app=terminated(exe.as_os_str())?;
    let cwd=terminated(exe.parent().context("Missing private worker directory")?.as_os_str())?;
    let mut command=Vec::new();
    quoted_arg(&mut command,exe.as_os_str())?;
    for arg in args { command.push(b' ' as u16);quoted_arg(&mut command,arg)?; }
    command.push(0);
    ensure!(command.len()<=32767,"Private worker command line exceeds limit");
    let env=environment(extra_env)?;
    let attributes=if handles.is_empty(){None}else{Some(Attributes::new(handles)?)};
    let mut startup=STARTUPINFOEXW::default();
    startup.StartupInfo.cb=if attributes.is_some(){size_of::<STARTUPINFOEXW>()}else{size_of::<STARTUPINFOW>()} as u32;
    if let Some(attributes)=&attributes { startup.lpAttributeList=attributes.raw; }
    let flags=CREATE_UNICODE_ENVIRONMENT|CREATE_NO_WINDOW|
        if attributes.is_some(){EXTENDED_STARTUPINFO_PRESENT}else{windows::Win32::System::Threading::PROCESS_CREATION_FLAGS(0)};
    let mut process=PROCESS_INFORMATION::default();
    // SAFETY: exact executable path; writable command line, valid private
    // Unicode env block and current directory; initialized STARTUPINFOEX
    // explicitly whitelists only these owned inheritable duplicates.
    unsafe {
        CreateProcessW(PCWSTR(app.as_ptr()),Some(PWSTR(command.as_mut_ptr())),None,None,attributes.is_some(),
            flags,Some(env.as_ptr().cast()),PCWSTR(cwd.as_ptr()),&startup.StartupInfo,&mut process)?;
    }
    // SAFETY: CreateProcessW success transfers both owned handles. Thread is
    // not used (no injection/suspension/termination), close immediately.
    let handle=unsafe { OwnedHandle::from_raw_handle(process.hProcess.0) };
    let _thread=unsafe { OwnedHandle::from_raw_handle(process.hThread.0) };
    // Do not return an error after successful spawn that could encourage a
    // caller to roll back while an unaccounted candidate is still running.
    // Later PID/ACK validation uses this retained exact process handle.
    Ok(ProcessHandle {handle,pid:process.dwProcessId})
}
fn spawn_probe(exe:&Path,args:&[OsString],extra_env:&[(OsString,OsString)]) -> Result<Probe> {
    let (request_read,request_write)=pipe()?;
    let (ack_read,ack_write)=pipe()?;
    let request_child=inheritable(&request_read)?;
    let ack_child=inheritable(&ack_write)?;
    drop(request_read);drop(ack_write);
    let mut env=extra_env.to_vec();
    env.push((OsString::from(REQUEST_HANDLE_ENV),OsString::from((request_child.as_raw_handle() as usize).to_string())));
    env.push((OsString::from(ACK_HANDLE_ENV),OsString::from((ack_child.as_raw_handle() as usize).to_string())));
    let handles=[HANDLE(request_child.as_raw_handle()),HANDLE(ack_child.as_raw_handle())];
    let process=spawn_child(exe,args,&env,&handles)?;
    // Close parent copies immediately so ACK EOF accurately reflects child
    // closure and challenge EOF accurately reflects parent closure.
    drop(request_child);drop(ack_child);
    Ok(Probe {process,request:Some(request_write),ack:ack_read})
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum GateState { AwaitReady, AwaitGo, Armed, Rejected, Consumed }
struct HandoffGate { binding: Binding, parent: ProcessHandle, state: GateState }
pub(super) struct ApplyPermit { binding: Binding }
impl ApplyPermit {
    pub(super) fn txid(&self)->String { self.binding.txid().iter().map(|b|format!("{b:02x}")).collect() }
    pub(super) fn digest(&self)->String { self.binding.manifest_digest().iter().map(|b|format!("{b:02x}")).collect() }
}
impl HandoffGate {
    fn new(binding: Binding, parent: ProcessHandle) -> Result<Self> {
        ensure!(binding.worker_pid()==parent.verify_pid()? && binding.child_pid()==std::process::id()
            && parent.wait_exit(Duration::ZERO)?.is_none(),"Private handoff parent is not the exact live process");
        Ok(Self { binding, parent, state:GateState::AwaitReady })
    }
    fn ready(&mut self) -> Result<[u8;health_wire::FRAME_LEN]> {
        ensure!(self.state==GateState::AwaitReady && self.parent.wait_exit(Duration::ZERO)?.is_none(),
            "Private handoff READY not allowed");
        self.state=GateState::AwaitGo;
        Ok(handoff_frame(&self.binding,READY_MAGIC))
    }
    fn accept_go(&mut self, frame:&[u8]) -> Result<()> {
        if self.state!=GateState::AwaitGo || frame!=handoff_frame(&self.binding,GO_MAGIC) {
            self.state=GateState::Rejected;
            bail!("Private worker GO does not match the exact READY challenge");
        }
        self.state=GateState::Armed;
        Ok(())
    }
    fn permit(&mut self, timeout:Duration) -> Result<ApplyPermit> {
        ensure!(self.state==GateState::Armed,"Private worker has not received exact GO");
        ensure!(self.parent.wait_exit(timeout)?.is_some(),"Old parent process has not exited");
        self.state=GateState::Consumed;
        Ok(ApplyPermit {binding:self.binding.clone()})
    }
}
fn handoff_frame(binding: &Binding, magic: &[u8;8]) -> [u8;health_wire::FRAME_LEN] {
    let mut frame=binding.request_frame();frame[..8].copy_from_slice(magic);frame
}
const READY_MAGIC:&[u8;8]=b"RBW1RDY\0";
const GO_MAGIC:&[u8;8]=b"RBW1GO\0\0";

use super::paired_tx::{LeaseBundle, PreparedHandoff};

const REQUEST_MAGIC:&[u8;8]=b"RBW1REQ\0";
const WORKER_REQUEST_ENV:&str="REBIRTH_WORKER_REQUEST_HANDLE";
const WORKER_READY_ENV:&str="REBIRTH_WORKER_READY_HANDLE";
const WORKER_PARENT_ENV:&str="REBIRTH_WORKER_PARENT_HANDLE";
const WORKER_INSTALL_ENV:&str="REBIRTH_WORKER_INSTALL_HANDLE";
const WORKER_UPDATE_ENV:&str="REBIRTH_WORKER_UPDATE_HANDLE";
const WORKER_SESSION_ENV:&str="REBIRTH_WORKER_SESSION_HANDLE";
const WORKER_ENV:[&str;6]=[WORKER_REQUEST_ENV,WORKER_READY_ENV,WORKER_PARENT_ENV,
    WORKER_INSTALL_ENV,WORKER_UPDATE_ENV,WORKER_SESSION_ENV];

struct ParentHandoff { process: ProcessHandle, binding: Binding, request: Option<File>, ready: File, ready_ok:bool }
impl ParentHandoff {
    fn await_ready(&mut self,deadline:Instant)->Result<()> {
        ensure!(!self.ready_ok,"Private worker READY already received");
        let ready=read_to_eof(&mut self.ready,health_wire::FRAME_LEN,deadline)?;
        ensure!(ready==handoff_frame(&self.binding,READY_MAGIC)
            && self.process.wait_exit(Duration::ZERO)?.is_none(),
            "Private worker did not send its exact READY challenge");
        self.ready_ok=true;
        Ok(())
    }
    fn send_go(&mut self)->Result<()> {
        ensure!(self.ready_ok && self.process.wait_exit(Duration::ZERO)?.is_none(),"Private worker not ready for GO");
        let mut request=self.request.take().context("Private worker GO already sent")?;
        request.write_all(&handoff_frame(&self.binding,GO_MAGIC))?;
        drop(request); // exact GO + EOF. Without GO the worker cannot apply.
        Ok(())
    }
}
struct IncomingHandoff { binding: Binding, gate: HandoffGate, request: File, ready: File, leases: LeaseBundle }

fn duplicate_parent_process()->Result<OwnedHandle> {
    let mut inherited=HANDLE::default();
    // SAFETY: take a real handle to this process, with only wait/query
    // rights. A pseudo-handle itself is never put in an inherited list.
    unsafe {
        let current=GetCurrentProcess();
        DuplicateHandle(current,current,current,&mut inherited,
            (PROCESS_QUERY_LIMITED_INFORMATION|PROCESS_SYNCHRONIZE).0,true,DUPLICATE_HANDLE_OPTIONS(0))?;
        Ok(OwnedHandle::from_raw_handle(inherited.0))
    }
}

fn spawn_handoff(exe:&Path,args:&[OsString],extra:&[(OsString,OsString)],prepared:&PreparedHandoff)->Result<ParentHandoff>{
    let (request_read,mut request_write)=pipe()?;
    let (ready_read,ready_write)=pipe()?;
    let inherited=[
        inheritable(&request_read)?,inheritable(&ready_write)?,duplicate_parent_process()?,
        inheritable(&prepared.leases.install)?,inheritable(&prepared.leases.update)?,inheritable(&prepared.leases.session)?,
    ];
    drop(request_read);drop(ready_write);
    let mut env=extra.to_vec();
    for (key,handle) in WORKER_ENV.into_iter().zip(&inherited) {
        env.push((key.into(),(handle.as_raw_handle() as usize).to_string().into()));
    }
    let handles=inherited.each_ref().map(|h|HANDLE(h.as_raw_handle()));
    let process=spawn_child(exe,args,&env,&handles)?;
    drop(inherited); // helper now owns exactly the six child duplicates
    let mut nonce=[0u8;32];
    SystemRandom::new().fill(&mut nonce).map_err(|_|anyhow!("Cannot create private worker challenge"))?;
    let binding=Binding::from_hex(&prepared.txid,&prepared.candidate.digest,nonce,
        process.verify_pid()?,std::process::id()).map_err(anyhow::Error::msg)?;
    request_write.write_all(&handoff_frame(&binding,REQUEST_MAGIC))?;
    Ok(ParentHandoff{process,binding,request:Some(request_write),ready:ready_read,ready_ok:false})
}

fn observed_parent_pid()->Result<u32>{
    // SAFETY: snapshot returns an owned handle and we only read process IDs.
    let snapshot=unsafe{OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0)?.0)};
    let raw=HANDLE(snapshot.as_raw_handle());
    let mut entry=PROCESSENTRY32W{dwSize:size_of::<PROCESSENTRY32W>() as u32,..Default::default()};
    unsafe{Process32FirstW(raw,&mut entry)?;}
    loop{
        if entry.th32ProcessID==std::process::id(){
            ensure!(entry.th32ParentProcessID!=0 && entry.th32ParentProcessID!=entry.th32ProcessID,"Missing private worker parent");
            return Ok(entry.th32ParentProcessID);
        }
        unsafe{Process32NextW(raw,&mut entry)?;}
    }
}
fn private_handle(key:&str)->Result<usize>{
    let value=std::env::var(key).context("Missing private worker handle marker")?;
    let handle=value.parse::<usize>().context("Invalid private worker handle marker")?;
    ensure!(handle!=0 && handle!=usize::MAX && handle.to_string()==value,"Invalid canonical private worker handle");
    Ok(handle)
}

fn read_request_frame(file:&mut File,deadline:Instant)->Result<Binding>{
    let mut bytes=[0u8;health_wire::FRAME_LEN];
    let mut done=0;
    while done<bytes.len(){
        ensure!(Instant::now()<=deadline,"Private worker request deadline expired");
        match available(file)?{
            None=>bail!("Private parent exited before request"),
            Some(count) if count>0=>{
                let count=count as usize;
                ensure!(count<=bytes.len()-done,"Unexpected trailing worker request data");
                file.read_exact(&mut bytes[done..done+count])?;
                done+=count;
            }
            Some(_)=>std::thread::sleep(deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(10))),
        }
    }
    ensure!(&bytes[..8]==REQUEST_MAGIC,"Wrong private worker request type");
    bytes[..8].copy_from_slice(b"RBH1REQ\0");
    Binding::read_request(Cursor::new(bytes)).map_err(anyhow::Error::msg)
}

fn receive_handoff(deadline:Instant)->Result<IncomingHandoff>{
    let mut handles=[HANDLE::default();6];
    let mut unique=BTreeSet::new();
    for (i,key) in WORKER_ENV.into_iter().enumerate(){
        let raw=private_handle(key)?;
        ensure!(unique.insert(raw),"Duplicate private worker handle");
        handles[i]=HANDLE(raw as _);
    }
    // Verify all expected handle kinds and flags before claiming ownership.
    // The production entry must authenticate the signed helper and parent
    // image separately before using any returned lease for actual mutation.
    for (i,handle) in handles.iter().enumerate(){
        let mut flags=0;
        unsafe{GetHandleInformation(*handle,&mut flags)?;}
        ensure!(flags&HANDLE_FLAG_INHERIT.0!=0 && flags&HANDLE_FLAG_PROTECT_FROM_CLOSE.0==0,"Invalid inherited worker handle flags");
        if i<2 { ensure!(unsafe{GetFileType(*handle)}==FILE_TYPE_PIPE,"Invalid inherited worker pipe"); }
        if i>2 { ensure!(unsafe{GetFileType(*handle)}==FILE_TYPE_DISK,"Invalid inherited worker lock"); }
    }
    let parent_pid=unsafe{GetProcessId(handles[2])};
    ensure!(parent_pid!=0 && parent_pid==observed_parent_pid()?,"Inherited worker PROCESS is not the actual old parent");
    for handle in &handles { unsafe{SetHandleInformation(*handle,HANDLE_FLAG_INHERIT.0,HANDLE_FLAGS(0))?;} }
    // SAFETY: six distinct live handles in this helper were explicitly
    // inherited with validated types/flags. Clear inheritance before any
    // further child process; exact lease identities are checked by Layout.
    let (mut request,ready,parent,leases)=unsafe{
        (File::from_raw_handle(handles[0].0),File::from_raw_handle(handles[1].0),
            ProcessHandle{handle:OwnedHandle::from_raw_handle(handles[2].0),pid:parent_pid},
            LeaseBundle{install:File::from_raw_handle(handles[3].0),update:File::from_raw_handle(handles[4].0),
                session:File::from_raw_handle(handles[5].0)})
    };
    let binding=read_request_frame(&mut request,deadline)?;
    let gate=HandoffGate::new(binding.clone(),parent)?;
    Ok(IncomingHandoff{binding,gate,request,ready,leases})
}
use super::paired_tx::{Engine,ReceiptRef,State};
use super::{signed::LAUNCHER_NAME,receipt};

pub(super) fn worker_markers()->[bool;6]{WORKER_ENV.map(|name|std::env::var_os(name).is_some())}
pub(super) const WORKER_ARG:&str="--rebirth-update-worker";

fn image_path(process:HANDLE)->Result<PathBuf>{
    let mut wide=[0u16;32768];
    let mut len=wide.len() as u32;
    // SAFETY: live queried PROCESS handle and initialized writable buffer.
    unsafe{QueryFullProcessImageNameW(process,PROCESS_NAME_WIN32,PWSTR(wide.as_mut_ptr()),&mut len)?;}
    ensure!(len>0 && (len as usize)<wide.len(),"Could not resolve worker process image");
    Ok(PathBuf::from(OsString::from_wide(&wide[..len as usize])))
}
fn same_path(a:&Path,b:&Path)->bool{
    let mut a=a.components();let mut b=b.components();
    loop{
        match (a.next(),b.next()){
            (Some(x),Some(y)) if x.as_os_str().eq_ignore_ascii_case(y.as_os_str())=>(),
            (None,None)=>return true,
            _=>return false,
        }
    }
}

/// Read-only exact manual-runner check. Cooperating launches are excluded
/// by the inherited/owned leases and pending startup gate. A process
/// snapshot is not a guarantee against arbitrary same-user manual spawning.
fn ensure_pair_stopped(base:&Path)->Result<()> {
    let core=base.join("install/vodka.exe");
    let launcher=base.join("install").join(LAUNCHER_NAME);
    let inspect=||->Result<bool>{
        let snapshot=unsafe{OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0)?.0)};
        let handle=HANDLE(snapshot.as_raw_handle());
        let mut entry=PROCESSENTRY32W{dwSize:size_of::<PROCESSENTRY32W>() as u32,..Default::default()};
        unsafe{Process32FirstW(handle,&mut entry)?;}
        loop{
            let end=entry.szExeFile.iter().position(|&c|c==0).unwrap_or(entry.szExeFile.len());
            let name=OsString::from_wide(&entry.szExeFile[..end]);
            if let Some(expected)=[&core,&launcher].into_iter().find(|path|path.file_name().is_some_and(|n|n.eq_ignore_ascii_case(&name))){
                let process=unsafe{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,false,entry.th32ProcessID)};
                match process{
                    Err(error) if error.code()==ERROR_INVALID_PARAMETER.to_hresult()=>(),
                    Err(error)=>return Err(error.into()),
                    Ok(raw)=>{
                        let _pin=unsafe{OwnedHandle::from_raw_handle(raw.0)};
                        let actual=image_path(raw)?;
                        if same_path(&actual,expected){return Ok(true);}
                        if expected.exists() && same_file::is_same_file(&actual,expected)?{return Ok(true);}
                    }
                }
            }
            match unsafe{Process32NextW(handle,&mut entry)}{
                Ok(())=>(),
                Err(error) if error.code()==ERROR_NO_MORE_FILES.to_hresult()=>return Ok(false),
                Err(error)=>return Err(error.into()),
            }
        }
    };
    match inspect(){
        Ok(false)=>Ok(()),
        Ok(true)=>bail!("Close the selected Rebirth game/launcher before continuing the signed update"),
        Err(_)=>bail!("Could not verify that all selected Rebirth processes are stopped; retained update evidence"),
    }
}

pub(super) fn begin_parent_handoff(helper:&crate::updater::paired_tx::HelperBundle,engine:Engine)->Result<()> {
    let prepared=engine.into_handoff()?;
    let mut child=spawn_handoff(&helper.path,&[WORKER_ARG.into()],&[],&prepared)?;
    child.await_ready(Instant::now()+Duration::from_secs(30))?;
    child.send_go()?;
    // Original leases live until now; the child holds verified no-share
    // duplicates continuously. Caller must order normal launcher exit next.
    drop(child);drop(prepared);
    Ok(())
}

pub(super) struct WorkerOutcome{pub(super) installed:Option<ReceiptRef>,pub(super) rolled_back:bool}
fn terminal(mut engine:Engine)->Result<WorkerOutcome>{
    let rolled_back=engine.state()==State::RolledBack;
    let (token,installed)=engine.with_terminal_receipt(|layout,proof|{
        let installed=if proof.state()==State::Committed {Some(proof.candidate().reference.clone())}
            else{proof.previous().map(|old|old.reference.clone())};
        let token=receipt::publish(layout,proof)?;
        Ok((token,installed))
    })?;
    engine.archive_after_receipt(token)?;
    Ok(WorkerOutcome{installed,rolled_back})
}
fn rollback_live(mut engine:Engine,base:&Path)->Result<WorkerOutcome>{
    ensure_pair_stopped(base)?;
    engine.recover_for_bootstrap()?;
    terminal(engine)
}
fn health_and_terminal(mut engine:Engine,base:&Path)->Result<WorkerOutcome>{
    let launcher=match engine.candidate_executable(){
        Ok(candidate)=>candidate,
        Err(_)=>return rollback_live(engine,base),
    };
    let probe=spawn_probe(launcher.path(),&[health_wire::HEALTH_ARG.into()],&[]);
    drop(launcher);
    let mut probe=match probe{Ok(probe)=>probe,Err(_)=>return rollback_live(engine,base)};
    let result=probe.await_health(engine.txid(),engine.candidate_digest(),Duration::from_secs(45));
    match result{
        Ok(proof)=>{
            engine.commit_verified(proof)?;
            terminal(engine)
        }
        Err(_)=>{
            // Never restore an executable while the exact candidate process
            // remains live. Leave active and all backups for stable recovery.
            ensure!(probe.process.wait_exit(Duration::ZERO)?.is_some(),
                "Candidate health failed and the candidate is still running. Close it and reopen the Rebirth bootstrap; update evidence is retained.");
            drop(probe);
            rollback_live(engine,base)
        }
    }
}

pub(super) fn run_private_worker(base:&Path,key:&[u8;32])->Result<WorkerOutcome>{
    let IncomingHandoff{binding,mut gate,mut request,mut ready,leases}=receive_handoff(Instant::now()+Duration::from_secs(30))?;
    let expected=base.join("install").join(LAUNCHER_NAME);
    let actual=image_path(gate.parent.raw())?;
    ensure!(same_path(&actual,&expected) && same_file::is_same_file(&actual,&expected)?,
        "Private worker parent is not the exact installed Rebirth launcher");
    let txid=binding.txid().iter().map(|b|format!("{b:02x}")).collect::<String>();
    let digest=binding.manifest_digest().iter().map(|b|format!("{b:02x}")).collect::<String>();
    let mut engine=Engine::resume_adopted(base,key,leases,&txid,&digest)?;
    ensure!(engine.has_previous(),"Existing-launcher handoff requires an authenticated predecessor");
    // Engine has verified that the exact actual installed old launcher
    // bytes, signed old receipt, staged candidate and plan match. Only now
    // tell the old launcher it may issue its explicit GO and exit.
    ready.write_all(&gate.ready()?)?;drop(ready);
    let go=read_to_eof(&mut request,health_wire::FRAME_LEN,Instant::now()+Duration::from_secs(30))?;
    drop(request);
    gate.accept_go(&go)?;
    let permit=gate.permit(Duration::from_secs(30))?;
    ensure_pair_stopped(base)?;
    if engine.apply_verified(permit).is_err(){return rollback_live(engine,base);}
    health_and_terminal(engine,base)
}
pub(super) fn run_fresh(mut engine:Engine,permit:super::paired_bootstrap::FreshPermit,base:&Path)->Result<WorkerOutcome>{
    ensure_pair_stopped(base)?;
    if engine.apply_fresh(permit).is_err(){return rollback_live(engine,base);}
    health_and_terminal(engine,base)
}
pub(super) fn recover_pending(base:&Path,key:&[u8;32])->Result<WorkerOutcome>{
    let mut engine=Engine::resume_pending(base,key)?;
    ensure_pair_stopped(base)?;
    engine.recover_for_bootstrap()?;
    terminal(engine)
}
pub(super) fn relay_current(base:&Path,key:&[u8;32],expected:Option<&ReceiptRef>)->Result<()>{
    let pinned=super::paired_tx::pin_current_relay(base,key,expected)?;
    // No private marker or inherited handles in a normal launcher process.
    let process=spawn_child(pinned.path(),&[],&[],&[])?;
    drop(process);drop(pinned);
    Ok(())
}
pub(super) fn relay_stable_helper(helper:&crate::updater::paired_tx::HelperBundle)->Result<()>{
    // The independently signed bundle's own directory/exe pins outlive
    // CreateProcess. No user-selected path or arbitrary startup arguments.
    let process=spawn_child(&helper.path,&[],&[],&[])?;
    drop(process);
    Ok(())
}
#[cfg(test)]
#[path="paired_worker_e2e_tests.rs"]
mod e2e_tests;
#[cfg(test)]
#[path="paired_worker_tests.rs"]
mod tests;
