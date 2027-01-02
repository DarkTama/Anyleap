//! The client against a real `adbd`, on an emulator. The stand-in and the client come from the
//! same hand and could share a mistake.
//!
//! Ignored: it needs Wireless Debugging with its pairing dialog open, the two ports forwarded
//! to this computer, and these variables:
//! `ANYLEAP_ADB_PAIR_PORT`, `ANYLEAP_ADB_CONNECT_PORT`, `ANYLEAP_ADB_CODE`,
//! `ANYLEAP_ADB_KEY` and `ANYLEAP_ADB_OTHER_KEY` (files, RSA 2048, PKCS#8 DER) and
//! `ANYLEAP_ADB_PUBLIC_KEY` (the first key in `adb`'s form).
//!
//! The shell check is not proven here: only the Companion's own provider sees who called it.

use super::client::start;
use super::{adb_answers, adb_certificate, adb_pair, AdbError, ShellCheck, START};

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

struct Taken;

impl ShellCheck for Taken {
    fn seen(&self, _: String) -> bool {
        true
    }
}

#[test]
#[ignore = "needs an emulator with Wireless Debugging"]
fn pairs_connects_and_starts_on_a_real_adbd() {
    let pairing: u16 = var("ANYLEAP_ADB_PAIR_PORT").parse().unwrap();
    let connect: u16 = var("ANYLEAP_ADB_CONNECT_PORT").parse().unwrap();
    let code = var("ANYLEAP_ADB_CODE");
    let public = var("ANYLEAP_ADB_PUBLIC_KEY");
    let identity = |name| {
        let key = std::fs::read(var(name)).expect("the key file");
        (adb_certificate(key.clone()).expect("a certificate"), key)
    };
    let (cert, key) = identity("ANYLEAP_ADB_KEY");

    let other = format!("{}", (code.parse::<u32>().unwrap() + 1) % 1_000_000);
    let wrong = format!("{other:0>6}");
    let result = adb_pair(pairing, wrong, cert.clone(), key.clone(), public.clone());
    println!("pair, wrong code: {result:?}");
    assert_eq!(result, Err(AdbError::WrongCode));

    let result = adb_pair(pairing, code, cert.clone(), key.clone(), public);
    println!("pair, right code: {result:?}");
    assert_eq!(result, Ok(()));

    let answers = adb_answers(connect);
    println!("adb_answers, connect port: {answers}");
    assert!(answers);

    // 64 characters on standard input make "port" 64: the token arrived. It goes on detached.
    let program = "setsid sh -c 'read t; echo ready ${#t}; exec <&- >&-; sleep 45'";
    let token = "0123456789abcdef".repeat(4);
    let (stranger_cert, stranger_key) = identity("ANYLEAP_ADB_OTHER_KEY");
    let result = start(
        connect,
        stranger_cert,
        stranger_key,
        program,
        &token,
        &Taken,
        START,
    );
    println!("start, key never paired: {result:?}");
    assert_eq!(result, Err(AdbError::NotPaired));

    let result = start(connect, cert, key, program, &token, &Taken, START);
    println!("start, paired key, fixed command: {result:?}");
    assert_eq!(result, Ok(64));
}
