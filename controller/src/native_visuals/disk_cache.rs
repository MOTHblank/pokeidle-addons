//! Disposable, shared visual disk cache. Never traverse subdirectories or
//! delete unknown files; credentials, profiles and history are not cache data.
use std::{fs, io::{Read, Write}, path::{Path, PathBuf}, sync::Mutex, time::SystemTime};

const MAX_BYTES:u64=64*1024*1024;
const MAX_FILES:usize=4096;
static LOCK:Mutex<()>=Mutex::new(());

fn numbered(stem:&str,prefix:&str)->bool {
    stem.strip_prefix(prefix).is_some_and(|id|
        !id.is_empty() && id.bytes().all(|b|b.is_ascii_digit()))
}
fn outfit(name:&str)->bool {
    name.rsplit_once('.').is_some_and(|(stem,ext)|
        numbered(stem,"outfit-") && matches!(ext,"img"|"json"|"tmp"))
}
fn retained(name:&str)->bool {
    let Some((stem,ext))=name.rsplit_once('.') else{return false};
    if ext=="img" && ["ball-","item-","pokemon-","pokemon-looktype-"]
        .iter().any(|prefix|numbered(stem,prefix)) {return true}
    matches!(name,"marker-atlas-sheet.img"|"marker-atlas.json"|"outfits-index.json"|
        "creatures-base.json"|"creatures-current.json"|"creatures-outland.json"|
        "creatures-forms.json"|"creatures-sprite-patches.json")
}
fn managed_tmp(name:&str)->bool {
    name.strip_suffix(".tmp").is_some_and(|stem|
        retained(&format!("{stem}.img")) || retained(&format!("{stem}.json")))
}
fn regular_root(root:&Path)->bool {
    fs::symlink_metadata(root).is_ok_and(|m|m.file_type().is_dir())
}
fn regular_file(path:&Path)->bool {
    fs::symlink_metadata(path).is_ok_and(|m|m.file_type().is_file())
}
fn remove_regular(path:&Path) {
    if regular_file(path) {let _=fs::remove_file(path);}
}

/// Delete obsolete per-looktype source sheets and stale staging files, then
/// evict oldest retained entries until the reserved space fits. All callers
/// hold LOCK; readers copy bytes before releasing it.
fn trim(root:&Path,reserve:u64,reserve_files:usize,budget:u64,count:usize)->bool {
    if !regular_root(root) {return false}
    let Ok(entries)=fs::read_dir(root) else{return false};
    let mut files=Vec::<(SystemTime,PathBuf,u64)>::new();
    let mut bytes=0u64;
    for entry in entries {
        let Ok(entry)=entry else{return false};
        let name=entry.file_name();
        let Some(name)=name.to_str() else{continue};
        if !(retained(name)||outfit(name)||managed_tmp(name)){continue}
        let Ok(meta)=fs::symlink_metadata(entry.path()) else{continue};
        if !meta.file_type().is_file(){continue}
        if outfit(name)||managed_tmp(name) {
            if fs::remove_file(entry.path()).is_ok(){continue}
        }
        bytes=bytes.saturating_add(meta.len());
        files.push((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),entry.path(),meta.len()));
    }
    files.sort_by(|a,b|a.0.cmp(&b.0).then_with(||a.1.cmp(&b.1)));
    let mut remaining=files.len();
    for (_,path,size) in files {
        if bytes.saturating_add(reserve)<=budget &&
            remaining.saturating_add(reserve_files)<=count {break}
        if fs::remove_file(path).is_ok() {
            bytes=bytes.saturating_sub(size);
            remaining=remaining.saturating_sub(1);
        }
    }
    bytes.saturating_add(reserve)<=budget && remaining.saturating_add(reserve_files)<=count
}

pub(super) fn prepare(root:&Path) {
    if let Ok(_guard)=LOCK.lock() {
        if !trim(root,0,0,MAX_BYTES,MAX_FILES) {
            crate::logging::warn("Visual cache cleanup incomplete; cached writes may be skipped");
        }
    }
}

pub(super) fn read(root:&Path,name:&str,limit:u64)->Option<Vec<u8>> {
    if !retained(name){return None}
    let _guard=LOCK.lock().ok()?;
    if !regular_root(root){return None}
    let path=root.join(name);
    let meta=fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len()==0 || meta.len()>limit{return None}
    let mut file=fs::OpenOptions::new().read(true).write(true).open(&path)
        .or_else(|_|fs::File::open(&path)).ok()?;
    let mut bytes=Vec::new();
    (&mut file).take(limit+1).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() as u64>limit{return None}
    // Best-effort LRU timestamp; cache reads still work on read-only files.
    let _=file.set_modified(SystemTime::now());
    Some(bytes)
}

pub(super) fn discard(root:&Path,name:&str) {
    if !retained(name){return}
    if let Ok(_guard)=LOCK.lock() {
        if regular_root(root){remove_regular(&root.join(name));}
    }
}

pub(super) fn write(root:&Path,name:&str,bytes:&[u8]) {
    if !retained(name)||bytes.is_empty()||bytes.len() as u64>MAX_BYTES{return}
    let Ok(_guard)=LOCK.lock() else{return};
    if !regular_root(root){return}
    let target=root.join(name);
    // Only evict or replace files owned by this cache; no symlinks.
    if let Ok(meta)=fs::symlink_metadata(&target) {
        if !meta.file_type().is_file(){return}
        if fs::remove_file(&target).is_err(){return}
    }
    if !trim(root,bytes.len() as u64,1,MAX_BYTES,MAX_FILES){return}
    let tmp=target.with_extension("tmp");
    let Ok(mut file)=fs::OpenOptions::new().write(true).create_new(true).open(&tmp)
        else{return};
    let written=file.write_all(bytes).is_ok();
    drop(file);
    if written && fs::rename(&tmp,&target).is_ok(){return}
    remove_regular(&tmp);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_only_owns_known_files_and_enforces_size_and_count() {
        let root=std::env::temp_dir().join(format!("moth-cache-test-{}-{:?}",
            std::process::id(),std::thread::current().id()).replace(['(',')'],""));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("outfit-12.img"),vec![0;50]).unwrap();
        fs::write(root.join("outfit-12.json"),b"manifest").unwrap();
        fs::write(root.join("pokemon-1.tmp"),b"stale").unwrap();
        fs::write(root.join("pokemon-1.img"),vec![0;5]).unwrap();
        fs::write(root.join("pokemon-2.img"),vec![0;5]).unwrap();
        fs::write(root.join("accounts.json"),b"keep").unwrap();
        fs::create_dir(root.join("Profiles")).unwrap();
        fs::write(root.join("Profiles").join("cookies.sqlite"),b"keep").unwrap();
        let old=SystemTime::UNIX_EPOCH+std::time::Duration::from_secs(1_000_000);
        fs::OpenOptions::new().write(true).open(root.join("pokemon-1.img"))
            .unwrap().set_modified(old).unwrap();
        assert!(trim(&root,5,1,10,2));
        assert!(!root.join("outfit-12.img").exists());
        assert!(!root.join("outfit-12.json").exists());
        assert!(!root.join("pokemon-1.tmp").exists());
        assert!(!root.join("pokemon-1.img").exists());
        assert!(root.join("pokemon-2.img").exists());
        assert!(root.join("accounts.json").exists());
        assert!(root.join("Profiles").join("cookies.sqlite").exists());
        write(&root,"pokemon-3.img",b"abc");
        assert_eq!(read(&root,"pokemon-3.img",3).as_deref(),Some(&b"abc"[..]));
        assert!(read(&root,"pokemon-3.img",2).is_none());
        assert!(read(&root,"accounts.json",100).is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
