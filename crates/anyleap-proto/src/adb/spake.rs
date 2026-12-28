//! Client side of the SPAKE2 variant of `adb` pairing, and its AES-128-GCM.
//!
//! After BoringSSL's `spake25519.cc` and the Android Open Source Project's `pairing_auth` and
//! `aes_128_gcm` (Apache-2.0). BoringSSL adds multiples of the group order to the password
//! scalar to clear a small-order part; `curve25519-dalek` reduces scalars, so the same is done
//! here by using the prime-order part of M and N with `w mod l`, and `x * 8(Q - wN)`.

use super::AdbError;
use curve25519_dalek::edwards::{CompressedEdwardsY, EdwardsPoint};
use curve25519_dalek::scalar::Scalar;
use curve25519_dalek::traits::IsIdentity;
use ring::rand::{SecureRandom, SystemRandom};
use ring::{aead, hkdf};
use sha2::{Digest, Sha512};
use zeroize::{Zeroize, Zeroizing};

/// The names count their trailing NUL.
const CLIENT_NAME: &[u8] = b"adb pair client\0";
const SERVER_NAME: &[u8] = b"adb pair server\0";

const M: [u8; 32] = [
    0x5a, 0xda, 0x7e, 0x4b, 0xf6, 0xdd, 0xd9, 0xad, 0xb6, 0x62, 0x6d, 0x32, 0x13, 0x1c, 0x6b, 0x5c,
    0x51, 0xa1, 0xe3, 0x47, 0xa3, 0x47, 0x8f, 0x53, 0xcf, 0xcf, 0x44, 0x1b, 0x88, 0xee, 0xd1, 0x2e,
];
const N: [u8; 32] = [
    0x10, 0xe3, 0xdf, 0x0a, 0xe3, 0x7d, 0x8e, 0x7a, 0x99, 0xb5, 0xfe, 0x74, 0xb4, 0x46, 0x72, 0x10,
    0x3d, 0xbd, 0xdc, 0xbd, 0x06, 0xaf, 0x68, 0x0d, 0x71, 0x32, 0x9a, 0x11, 0x69, 0x3b, 0xc7, 0x78,
];

#[derive(Clone, Copy)]
enum Role {
    Client,
    #[cfg(test)]
    Server,
}

fn prime_order_part(point: [u8; 32]) -> EdwardsPoint {
    let point = CompressedEdwardsY(point)
        .decompress()
        .expect("constant point of the curve");
    point.mul_by_cofactor() * Scalar::from(8u8).invert()
}

pub(crate) struct Spake {
    role: Role,
    /// SHA-512 of the password, and the same as a scalar.
    password_hash: Zeroizing<[u8; 64]>,
    w: Scalar,
    /// An eighth of the private scalar BoringSSL uses (`8x`).
    x: Scalar,
    message: [u8; 32],
}

impl Drop for Spake {
    fn drop(&mut self) {
        self.w.zeroize();
        self.x.zeroize();
    }
}

impl Spake {
    pub(crate) fn client(password: &[u8]) -> Spake {
        Spake::random(password, Role::Client)
    }

    #[cfg(test)]
    pub(crate) fn server(password: &[u8]) -> Spake {
        Spake::random(password, Role::Server)
    }

    fn random(password: &[u8], role: Role) -> Spake {
        let mut wide = Zeroizing::new([0u8; 64]);
        SystemRandom::new()
            .fill(wide.as_mut())
            .expect("the system's random source");
        Spake::with_private(password, *wide, role)
    }

    fn with_private(password: &[u8], mut wide: [u8; 64], role: Role) -> Spake {
        let password_hash = Zeroizing::new(<[u8; 64]>::from(Sha512::digest(password)));
        let w = Scalar::from_bytes_mod_order_wide(&password_hash);
        let x = Scalar::from_bytes_mod_order_wide(&wide);
        wide.zeroize();
        let mask = match role {
            Role::Client => M,
            #[cfg(test)]
            Role::Server => N,
        };
        let message = (EdwardsPoint::mul_base(&x).mul_by_cofactor() + prime_order_part(mask) * w)
            .compress()
            .to_bytes();
        Spake {
            role,
            password_hash,
            w,
            x,
            message,
        }
    }

    pub(crate) fn message(&self) -> [u8; 32] {
        self.message
    }

    pub(crate) fn finish(self, theirs: &[u8; 32]) -> Result<[u8; 64], AdbError> {
        let peer = CompressedEdwardsY(*theirs)
            .decompress()
            .ok_or(AdbError::Io)?;
        let mask = match self.role {
            Role::Client => N,
            #[cfg(test)]
            Role::Server => M,
        };
        let point = (peer - prime_order_part(mask) * self.w).mul_by_cofactor() * self.x;
        // Only a peer point that is the mask alone, or off it by a small-order part, ends here.
        if point.is_identity() {
            return Err(AdbError::Io);
        }
        let shared = Zeroizing::new(point.compress().to_bytes());
        let (client, server) = match self.role {
            Role::Client => (&self.message, theirs),
            #[cfg(test)]
            Role::Server => (theirs, &self.message),
        };
        let mut hash = Sha512::new();
        for part in [
            CLIENT_NAME,
            SERVER_NAME,
            client,
            server,
            shared.as_ref(),
            self.password_hash.as_ref(),
        ] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        Ok(hash.finalize().into())
    }
}

/// AES-128-GCM under a key from the SPAKE2 result; each direction counts its own nonce.
pub(crate) struct PairCipher {
    key: aead::LessSafeKey,
    sealed: u64,
    opened: u64,
}

fn nonce(counter: u64) -> aead::Nonce {
    let mut bytes = [0u8; aead::NONCE_LEN];
    bytes[..8].copy_from_slice(&counter.to_le_bytes());
    aead::Nonce::assume_unique_for_key(bytes)
}

impl PairCipher {
    pub(crate) fn new(material: &[u8; 64]) -> PairCipher {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]).extract(material);
        let info: [&[u8]; 1] = [b"adb pairing_auth aes-128-gcm key"];
        let key = prk
            .expand(&info, &aead::AES_128_GCM)
            .expect("16 bytes from HKDF");
        PairCipher {
            key: aead::LessSafeKey::new(aead::UnboundKey::from(key)),
            sealed: 0,
            opened: 0,
        }
    }

    pub(crate) fn seal(&mut self, data: &[u8]) -> Vec<u8> {
        let mut out = data.to_vec();
        self.key
            .seal_in_place_append_tag(nonce(self.sealed), aead::Aad::empty(), &mut out)
            .expect("a pairing packet is small");
        self.sealed = self.sealed.checked_add(1).expect("two packets a pairing");
        out
    }

    pub(crate) fn open(&mut self, data: &[u8]) -> Result<Vec<u8>, AdbError> {
        let mut out = data.to_vec();
        let plain = self
            .key
            .open_in_place(nonce(self.opened), aead::Aad::empty(), &mut out)
            .map_err(|_| AdbError::WrongCode)?
            .len();
        out.truncate(plain);
        self.opened = self.opened.checked_add(1).ok_or(AdbError::Io)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex<const N: usize>(s: &str) -> [u8; N] {
        std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
    }

    /// The private bytes the vectors were made with.
    fn seed() -> [u8; 64] {
        std::array::from_fn(|i| i as u8)
    }

    struct Vector {
        password: &'static [u8],
        msg: &'static str,
        server: &'static str,
        key: &'static str,
        /// `server` plus a point of order 8: only clearing it gives `twisted_key`.
        twisted: &'static str,
        twisted_key: &'static str,
    }

    // From an independent BigInteger implementation that a real `adbd` accepted.
    const VECTORS: [Vector; 3] = [
    Vector {
        // Password scalar ends in bits 100.
        password: b"vector-password-2",
        msg: "fc089f638a7fe63409c2d76f91af3f798ec3913bab37d501ecdf14c7b2924a20",
        server: "e72ee6c9251e856352bed5c1e730f9432f864ad459ad8f3eb8c8a8141403998c",
        key: "6d044572da7d3358e90fb07528fb9038b5e0869321b2a13239d87d87fa3708afdff3eeebeff9ff0ae6dd4241232897236cf64fe3116ccf25e32b995bd6f83c7c",
        twisted: "556f4d4f37dfc8d4ea07ea9cb182e436547a359e55ed1d2dec615d832140130d",
        twisted_key: "f4b43e6045652c7a6e9f67848e3b29c8f29f8f6456342aeda335e70755dcbf447674f071027e8e80293d905c896cc9f5b0a75f9ae620e5859b1b58a1bfe2afa0",
    },
    Vector {
        // Password scalar ends in bits 001.
        password: b"vector-password-9",
        msg: "af4f8326bbec1b81da86def04fbb1a4ae51b1f38fd5330c82284b78783db2a5b",
        server: "d875247d586a6fde4e26bb26c38e66fd0bc7621715332317c7377b4233bbae23",
        key: "a46fcc58b723fdd8229d0cc3b08df500e572bb11339b8d4328315781c3f462ec8b759ce2a14ec8fe34f95b8d22928d9aa970441142412771b27fea7ee636d375",
        twisted: "e0103fc664f5de1afae32c0c2b52aae890aa65064b44302e4793c57e5b6d9dd0",
        twisted_key: "ff01c3ed351c44874327322a5659bdb1625218ee59478abde6db7520ece151f5d388584da441db0d8c44feb95e910f9b03ec86e58dfb83d0dc4afc0c80f461f1",
    },
    Vector {
        // Password scalar ends in bits 010.
        password: b"vector-password-11",
        msg: "fff7ea6a02ad0f33521cb01e5ec55edd8dd9a895bc0bbd9f923e65a6a292f401",
        server: "9f653cfbc018fa28936abce89c7c9b795d32ca9d78c83d84b41253fdf0f56a1b",
        key: "5fa4f2d45cc9d76047de3f963c5ebd2d9c773db87609b476a62adfe93e4fa737e1c630088cd28f9e51d09af263ba7bebaf23db5e2627a2aa663ee69460b78f3e",
        twisted: "327179d5955fe25746df477a3d6eee0981b200cc831393922107d7c5a39076da",
        twisted_key: "53943a9bcb3e9b400a276457e85af9df1d15ab3d96aae1db9cbc3f0c4aee4b77e4adead649171afce1341705cf44dd47ff1072aa07cf6344f477f224d041319a",
    },
    ];

    #[test]
    fn client_message_and_key_match_the_vectors() {
        for v in VECTORS {
            let spake = Spake::with_private(v.password, seed(), Role::Client);
            assert_eq!(spake.message(), unhex::<32>(v.msg));
            assert_eq!(spake.finish(&unhex(v.server)).unwrap(), unhex::<64>(v.key));
        }
    }

    #[test]
    fn small_order_part_of_the_peer_point_does_not_reach_the_shared_point() {
        for v in VECTORS {
            let spake = Spake::with_private(v.password, seed(), Role::Client);
            let key = spake.finish(&unhex(v.twisted)).unwrap();
            assert_eq!(key, unhex::<64>(v.twisted_key));
        }
    }

    #[test]
    fn client_and_server_agree() {
        let client = Spake::client(b"123456 exported");
        let server = Spake::server(b"123456 exported");
        let (a, b) = (client.message(), server.message());
        assert_eq!(client.finish(&b).unwrap(), server.finish(&a).unwrap());
    }

    #[test]
    fn wrong_password_gives_different_keys() {
        let client = Spake::client(b"123456");
        let server = Spake::server(b"123457");
        let (a, b) = (client.message(), server.message());
        assert_ne!(client.finish(&b).unwrap(), server.finish(&a).unwrap());
    }

    #[test]
    fn peer_point_that_leaves_no_secret_is_refused() {
        let spake = Spake::client(b"123456");
        let only_the_mask = (prime_order_part(N) * spake.w).compress().to_bytes();
        assert!(spake.finish(&only_the_mask).is_err());
    }

    #[test]
    fn point_not_on_the_curve_is_refused() {
        let mut off = [0u8; 32];
        off[0] = 2; // y = 2 has no x.
        assert!(Spake::client(b"123456").finish(&off).is_err());
    }

    #[test]
    fn pair_cipher_seals_with_a_counted_nonce_and_opens_the_other_side() {
        let key: [u8; 64] = std::array::from_fn(|i| i as u8);
        let mut a = PairCipher::new(&key);
        assert_eq!(
            a.seal(b"hello"),
            unhex::<21>("20b437a272ba10878a1c6b83c19382de95affd9e3e")
        );
        assert_eq!(
            a.seal(b"hello"),
            unhex::<21>("e13e929f5e677bce3af53ec6320de0d6cd340aec7a")
        );
        let mut b = PairCipher::new(&key);
        assert_eq!(
            b.open(&unhex::<21>("20b437a272ba10878a1c6b83c19382de95affd9e3e"))
                .unwrap(),
            b"hello"
        );
        assert_eq!(
            b.open(&unhex::<21>("e13e929f5e677bce3af53ec6320de0d6cd340aec7a"))
                .unwrap(),
            b"hello"
        );
        assert!(b
            .open(&unhex::<21>("20b437a272ba10878a1c6b83c19382de95affd9e3e"))
            .is_err());
    }
}
