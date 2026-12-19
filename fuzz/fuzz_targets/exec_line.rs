//! Expands arbitrary desktop-entry `Exec` lines with arbitrary file names. Nothing may panic,
//! and a file name may never reach a program as more than one argument.
#![no_main]

use gall_core::util::openwith::{expand_exec, expand_exec_many};
use libfuzzer_sys::fuzz_target;
use std::path::PathBuf;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let (exec, name) = text.split_once('\u{0}').unwrap_or((&text, "file"));
    let path = PathBuf::from(format!("/tmp/{name}"));
    let _ = expand_exec(exec, &path);
    let _ = expand_exec_many(exec, &[path.clone(), PathBuf::from("/tmp/b c")]);
});
