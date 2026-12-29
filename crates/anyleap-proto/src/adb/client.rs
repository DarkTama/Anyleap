//! The connect port: `CNXN`, TLS, the shell check and the start of the helper.

use super::link::{self, Link};
use super::{AdbError, ShellCheck, ACTION, ANSWER, START};
use ring::rand::{SecureRandom, SystemRandom};
use rustls::{ClientConnection, StreamOwned};
use std::io::{Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

const CNXN: u32 = 0x4e58_4e43;
const STLS: u32 = 0x534c_5453;
const OPEN: u32 = 0x4e45_504f;
const OKAY: u32 = 0x5941_4b4f;
const CLSE: u32 = 0x4553_4c43;
const WRTE: u32 = 0x4554_5257;
/// From this version on there are no data checksums to look at.
const VERSION: u32 = 0x0100_0001;
const TLS_VERSION: u32 = 0x0100_0000;
const MAX_DATA: u32 = 256 * 1024;
const BANNER: &[u8] = b"host::features=shell_v2,cmd\0";
/// Checked before memory is reserved.
const MAX_MESSAGE: usize = 1024 * 1024;
/// Of all that one service says.
const MAX_OUTPUT: usize = 64 * 1024;
/// Longer than any path Android gives a package.
const MAX_APK: usize = 512;

const HELPER_CLASS: &str = "dev.anyleap.companion.shell.Helper";
/// The Companion's provider that notes who called it (SPEC-45 §4.3).
const PROOF_URI: &str = "content://dev.anyleap.companion.shellcheck";

struct Message {
    command: u32,
    arg0: u32,
    arg1: u32,
    data: Vec<u8>,
}

fn write(
    to: &mut impl Write,
    command: u32,
    arg0: u32,
    arg1: u32,
    data: &[u8],
) -> Result<(), AdbError> {
    let sum: u32 = data.iter().map(|b| u32::from(*b)).sum();
    let mut out = Vec::with_capacity(24 + data.len());
    for word in [command, arg0, arg1, data.len() as u32, sum, !command] {
        out.extend(word.to_le_bytes());
    }
    out.extend(data);
    to.write_all(&out)
        .and_then(|()| to.flush())
        .map_err(link::error)
}

fn read(from: &mut impl Read) -> Result<Message, AdbError> {
    let mut head = [0u8; 24];
    from.read_exact(&mut head).map_err(link::error)?;
    let word = |i: usize| u32::from_le_bytes(std::array::from_fn(|b| head[4 * i + b]));
    let size = word(3) as usize;
    if word(5) != !word(0) || size > MAX_MESSAGE {
        return Err(AdbError::Io);
    }
    let mut data = vec![0; size];
    from.read_exact(&mut data).map_err(link::error)?;
    Ok(Message {
        command: word(0),
        arg0: word(1),
        arg1: word(2),
        data,
    })
}

/// The hello that `adbd` answers with "start TLS". Any other answer, or none, is not `adbd`.
fn greet(link: &mut Link) -> Result<(), AdbError> {
    write(link, CNXN, VERSION, MAX_DATA, BANNER)?;
    match read(link) {
        Ok(reply) if reply.command == STLS => Ok(()),
        _ => Err(AdbError::NotAdbd),
    }
}

fn answers(port: u16, limit: Duration) -> bool {
    Link::open(port, Instant::now() + limit)
        .and_then(|mut link| greet(&mut link))
        .is_ok()
}

/// An authorised connection to `adbd`. It stays inside this module: what it runs is fixed here.
struct Adb {
    tls: StreamOwned<ClientConnection, Link>,
    streams: u32,
}

impl Adb {
    fn connect(port: u16, cert: Vec<u8>, key: Vec<u8>, until: Instant) -> Result<Adb, AdbError> {
        let mut link = Link::open(port, until)?;
        greet(&mut link)?;
        write(&mut link, STLS, TLS_VERSION, 0, &[])?;
        let conn = link::tls(cert, key, &mut link)?;
        let mut tls = StreamOwned::new(conn, link);
        // TLS 1.3: a refused client certificate only shows on the first read.
        match read(&mut tls)?.command {
            CNXN => Ok(Adb { tls, streams: 0 }),
            _ => Err(AdbError::NotAdbd),
        }
    }

    /// Opens `service`, gives it `input` once, and reads until `done` finds what it looks for
    /// (`Some`) or the service ends (`None`).
    fn run<T>(
        &mut self,
        service: &str,
        mut input: Option<&[u8]>,
        done: impl Fn(&[u8]) -> Option<T>,
    ) -> Result<Option<T>, AdbError> {
        self.streams += 1;
        let id = self.streams;
        write(
            &mut self.tls,
            OPEN,
            id,
            0,
            format!("{service}\0").as_bytes(),
        )?;
        let mut output = Vec::new();
        loop {
            let message = read(&mut self.tls)?;
            if message.arg1 != id {
                continue; // of a stream already closed
            }
            match message.command {
                OKAY => {
                    if let Some(input) = input.take() {
                        write(&mut self.tls, WRTE, id, message.arg0, input)?;
                    }
                }
                WRTE => {
                    if message.data.len() > MAX_OUTPUT - output.len() {
                        return Err(AdbError::Io);
                    }
                    output.extend(&message.data);
                    write(&mut self.tls, OKAY, id, message.arg0, &[])?;
                    if let Some(found) = done(&output) {
                        write(&mut self.tls, CLSE, id, message.arg0, &[])?;
                        return Ok(Some(found));
                    }
                }
                CLSE => return Ok(None),
                _ => {}
            }
        }
    }

    fn command(&mut self, command: &str) -> Result<(), AdbError> {
        self.run(&format!("exec:{command}"), None, |_| None::<()>)?;
        Ok(())
    }

    /// The command calls the Companion's own provider with a fresh number. Android tells that
    /// provider the caller's user id, and it notes the number only when that is `shell`'s: no
    /// app can imitate it, whatever it was granted. The check holds for this connection only.
    fn shell_check(&mut self, check: &dyn ShellCheck) -> Result<(), AdbError> {
        let mut random = [0u8; 16];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| AdbError::Io)?;
        let nonce: String = random.iter().map(|b| format!("{b:02x}")).collect();
        self.command(&format!(
            "content call --uri {PROOF_URI} --method seen --arg {nonce}"
        ))?;
        // A panic of the Companion's callback counts as not seen.
        match catch_unwind(AssertUnwindSafe(|| check.seen(nonce))) {
            Ok(true) => Ok(()),
            _ => Err(AdbError::NotShell),
        }
    }
}

/// Starts `program` detached from the `adb` session, with the session's standard input. The
/// shell stays, so that `adbd` does not end the session before the program has left it.
fn detached(program: &str) -> String {
    format!("exec 3<&0; ({program} <&3 3<&- 2>/dev/null &); sleep 20")
}

/// The port of the line `ready <port>`.
fn ready(output: &[u8]) -> Option<u16> {
    let text = std::str::from_utf8(output).ok()?;
    let lines = &text[..=text.rfind('\n')?];
    lines
        .lines()
        .find_map(|line| line.strip_prefix("ready ")?.parse().ok())
        .filter(|port| *port != 0)
}

pub(super) fn start(
    port: u16,
    cert: Vec<u8>,
    key: Vec<u8>,
    program: &str,
    token: &str,
    check: &dyn ShellCheck,
    limit: Duration,
) -> Result<u16, AdbError> {
    let mut adb = Adb::connect(port, cert, key, Instant::now() + limit)?;
    adb.shell_check(check)?;
    let input = zeroize::Zeroizing::new(format!("{token}\n").into_bytes());
    adb.run(&format!("exec:{}", detached(program)), Some(&input), ready)
        .ok()
        .flatten()
        .ok_or(AdbError::HelperDidNotStart)
}

fn refresh(
    port: u16,
    cert: Vec<u8>,
    key: Vec<u8>,
    check: &dyn ShellCheck,
    limit: Duration,
) -> Result<(), AdbError> {
    Adb::connect(port, cert, key, Instant::now() + limit)?.shell_check(check)
}

/// The path Android gives an installed package, and nothing a shell would read as more.
fn is_apk(path: &str) -> bool {
    path.len() <= MAX_APK
        && path
            .strip_prefix("/data/app/")
            .and_then(|rest| rest.strip_suffix(".apk"))
            .is_some_and(|name| {
                !name.is_empty()
                    && !path.contains("..")
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_=~./-".contains(&b))
            })
}

/// True when the listener answers `CNXN` with `STLS`, as `adbd` does. Sends nothing secret.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn adb_answers(port: u16) -> bool {
    answers(port, ANSWER)
}

/// Starts the helper of the package at `apk` and returns the port it listens on. `token` goes
/// to its standard input, after `check` has shown that the other side runs as `shell`. All of it
/// takes at most `limit_ms`, and never longer than a start may.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn adb_start_helper(
    port: u16,
    cert: Vec<u8>,
    key: Vec<u8>,
    apk: String,
    token: String,
    check: Box<dyn ShellCheck>,
    limit_ms: u32,
) -> Result<u16, AdbError> {
    if !is_apk(&apk) || token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AdbError::HelperDidNotStart);
    }
    let program = format!("CLASSPATH={apk} setsid app_process /system/bin {HELPER_CLASS}");
    let limit = START.min(Duration::from_millis(limit_ms.into()));
    start(port, cert, key, &program, &token, check.as_ref(), limit)
}

/// Connects and runs the shell check, nothing else: `adbd` forgets a key that has not connected
/// for some days. Starts nothing.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn adb_refresh_key(
    port: u16,
    cert: Vec<u8>,
    key: Vec<u8>,
    check: Box<dyn ShellCheck>,
) -> Result<(), AdbError> {
    refresh(port, cert, key, check.as_ref(), ACTION)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{
        adbd, client_identity, message, refused_before_connecting, replies, silent, Adbd, Check,
    };
    use super::*;
    use std::time::Instant;

    const LIMIT: Duration = Duration::from_secs(3);
    const APK: &str = "/data/app/~~Ab1_x==/dev.anyleap.companion-Cd2-y==/base.apk";

    fn token() -> String {
        "0123456789abcdef".repeat(4)
    }

    fn run(port: u16, check: &dyn ShellCheck, limit: Duration) -> Result<u16, AdbError> {
        let (cert, key) = client_identity();
        start(port, cert, key, "program", &token(), check, limit)
    }

    #[test]
    fn helper_gets_the_token_on_stdin_after_the_shell_check() {
        let (port, seen) = adbd(Adbd {
            paired: true,
            helper: Some("ready 40123\n"),
        });
        assert_eq!(run(port, &Check(seen.clone()), LIMIT), Ok(40123));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.input, format!("{}\n", token()).into_bytes());
        assert!(is_check(&seen.services[0]), "{}", seen.services[0]);
        assert_eq!(
            seen.services[1..],
            ["exec:exec 3<&0; (program <&3 3<&- 2>/dev/null &); sleep 20"]
        );
    }

    fn is_check(service: &str) -> bool {
        service
            .strip_prefix(
                "exec:content call --uri content://dev.anyleap.companion.shellcheck \
                 --method seen --arg ",
            )
            .is_some_and(|nonce| nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    #[test]
    fn every_connection_needs_its_own_shell_check_before_the_token() {
        let (port, seen) = adbd(Adbd {
            paired: true,
            helper: Some("ready 40123\n"),
        });
        assert_eq!(run(port, &Check(seen.clone()), LIMIT), Ok(40123));
        // The check that passed a moment ago counts for nothing here.
        assert_eq!(run(port, &NotSeen, LIMIT), Err(AdbError::NotShell));
        let seen = seen.lock().unwrap();
        // Check and start on the first connection, only a check on the second.
        assert_eq!(seen.connections, [1, 1, 2]);
        assert!(is_check(&seen.services[0]) && is_check(&seen.services[2]));
        assert_ne!(seen.services[0], seen.services[2], "the same number twice");
        assert_eq!(seen.input, format!("{}\n", token()).into_bytes());
        assert_eq!(seen.input_connection, Some(1));
    }

    #[test]
    fn exported_start_runs_the_fixed_class_of_the_apk() {
        let (port, seen) = adbd(Adbd {
            paired: true,
            helper: Some("ready 40123\n"),
        });
        let (cert, key) = client_identity();
        let check = Box::new(Check(seen.clone()));
        let started = adb_start_helper(port, cert, key, APK.to_string(), token(), check, 3_000);
        assert_eq!(started, Ok(40123));
        let start = seen.lock().unwrap().services.last().cloned().unwrap();
        assert_eq!(
            start,
            format!(
                "exec:exec 3<&0; (CLASSPATH={APK} setsid app_process /system/bin \
                 dev.anyleap.companion.shell.Helper <&3 3<&- 2>/dev/null &); sleep 20"
            )
        );
    }

    #[test]
    fn refreshing_the_key_checks_the_shell_and_starts_nothing() {
        let (port, seen) = adbd(Adbd {
            paired: true,
            helper: Some("ready 40123\n"),
        });
        let (cert, key) = client_identity();
        assert_eq!(
            refresh(port, cert, key, &Check(seen.clone()), LIMIT),
            Ok(())
        );
        let seen = seen.lock().unwrap();
        assert!(seen.input.is_empty());
        assert_eq!(seen.services.len(), 1, "something was started");
        assert!(is_check(&seen.services[0]));
    }

    #[test]
    fn exported_refresh_starts_nothing() {
        let (port, seen) = adbd(Adbd {
            paired: true,
            helper: Some("ready 40123\n"),
        });
        let (cert, key) = client_identity();
        let check = Box::new(Check(seen.clone()));
        assert_eq!(adb_refresh_key(port, cert, key, check), Ok(()));
        assert_eq!(seen.lock().unwrap().services.len(), 1);
    }

    #[test]
    fn refreshing_a_key_that_is_not_accepted_or_not_shell_is_said() {
        for (paired, error) in [(false, AdbError::NotPaired), (true, AdbError::NotShell)] {
            let (port, seen) = adbd(Adbd {
                paired,
                helper: None,
            });
            let (cert, key) = client_identity();
            assert_eq!(refresh(port, cert, key, &NotSeen, LIMIT), Err(error));
            assert!(seen.lock().unwrap().input.is_empty());
        }
    }

    #[test]
    fn key_that_was_never_paired_is_said() {
        let (port, seen) = adbd(Adbd {
            paired: false,
            helper: None,
        });
        assert_eq!(
            run(port, &Check(seen.clone()), LIMIT),
            Err(AdbError::NotPaired)
        );
        assert!(seen.lock().unwrap().services.is_empty());
    }

    #[test]
    fn listener_that_is_not_adbd_is_said_in_time() {
        let oversized = {
            let mut reply = message(super::STLS, 0, 0, &[]);
            reply[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
            reply
        };
        for port in [
            silent(),
            replies(b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec()),
            replies(oversized),
        ] {
            let began = Instant::now();
            let nobody = Check(Default::default());
            let limit = Duration::from_millis(500);
            assert_eq!(run(port, &nobody, limit), Err(AdbError::NotAdbd));
            assert!(!super::answers(port, limit));
            assert!(began.elapsed() < Duration::from_secs(3));
        }
    }

    #[test]
    fn answers_is_true_for_adbd() {
        let (port, _) = adbd(Adbd {
            paired: false,
            helper: None,
        });
        assert!(super::answers(port, LIMIT));
    }

    struct NotSeen;
    impl ShellCheck for NotSeen {
        fn seen(&self, _: String) -> bool {
            false
        }
    }

    struct Broken;
    impl ShellCheck for Broken {
        fn seen(&self, _: String) -> bool {
            panic!("the record could not be read")
        }
    }

    #[test]
    fn without_the_shell_check_the_token_is_never_sent() {
        for check in [&NotSeen as &dyn ShellCheck, &Broken] {
            let (port, seen) = adbd(Adbd {
                paired: true,
                helper: Some("ready 40123\n"),
            });
            assert_eq!(run(port, check, LIMIT), Err(AdbError::NotShell));
            let seen = seen.lock().unwrap();
            assert!(seen.input.is_empty());
            assert_eq!(seen.services.len(), 1);
        }
    }

    #[test]
    fn helper_that_says_nothing_useful_did_not_start() {
        for helper in [None, Some("ready 0\n"), Some("ready 70000\n")] {
            let (port, seen) = adbd(Adbd {
                paired: true,
                helper,
            });
            let began = Instant::now();
            let limit = Duration::from_millis(700);
            let result = run(port, &Check(seen), limit);
            assert_eq!(result, Err(AdbError::HelperDidNotStart));
            assert!(began.elapsed() < Duration::from_secs(3));
        }
    }

    #[test]
    fn start_ends_within_the_time_it_was_given() {
        let (port, seen) = adbd(Adbd {
            paired: true,
            helper: None,
        });
        let (cert, key) = client_identity();
        let check = Box::new(Check(seen));
        let began = Instant::now();
        let started = adb_start_helper(port, cert, key, APK.to_string(), token(), check, 700);
        assert_eq!(started, Err(AdbError::HelperDidNotStart));
        assert!(began.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn odd_apk_or_token_is_refused_before_connecting() {
        let long = format!("{}0", token());
        let endless = format!("/data/app/{}/base.apk", "a".repeat(500));
        let odd = token().replace('a', ";");
        let cases = [
            ("/data/app/x/base.apk; reboot", token()),
            ("/data/app/../local/tmp/x.apk", token()),
            ("/sdcard/x.apk", token()),
            ("/data/app/$(id)/base.apk", token()),
            ("/data/app/a b/base.apk", token()),
            ("/data/app/.apk", token()),
            ("/data/app/x/base.apk\n", token()),
            (endless.as_str(), token()),
            (APK, long),
            (APK, odd),
            (APK, String::new()),
        ];
        for (apk, token) in cases {
            let (cert, key) = client_identity();
            let error = refused_before_connecting(|port| {
                let check = Box::new(NotSeen);
                adb_start_helper(port, cert, key, apk.to_string(), token, check, 3_000).map(|_| ())
            });
            assert_eq!(error, AdbError::HelperDidNotStart, "{apk}");
        }
    }
}
