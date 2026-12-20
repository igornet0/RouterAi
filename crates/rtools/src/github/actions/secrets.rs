//! Repository secrets (metadata listing, sealed writes, deletion).
//!
//! * `GET /repos/{o}/{r}/actions/secrets` — list secret names + timestamps
//!   (GitHub never returns values);
//! * `GET /repos/{o}/{r}/actions/secrets/public-key` — current sealed-box
//!   public key (`key_id` + base64 libsodium `crypto_box` public key);
//! * `PUT /repos/{o}/{r}/actions/secrets/{name}` — write `{ encrypted_value,
//!   key_id }` where `encrypted_value` is the base64 sealed-box ciphertext
//!   produced with the libsodium [`seal_secret`] construction;
//! * `DELETE /repos/{o}/{r}/actions/secrets/{name}` — delete (`204`).
//!
//! Security rules enforced by this module and the CLI:
//!   * secret values are never returned by any API call, never printed,
//!     never included in errors or `--json` output, and never persisted to
//!     `rtools` configuration;
//!   * a value is only ever held in memory for the duration of the sealed
//!     encryption; the plaintext buffer, the ephemeral secret key and the
//!     derived shared secret are wiped with `zeroize` as soon as they are no
//!     longer needed;
//!   * `set` / `delete` require explicit confirmation at the CLI layer.
//!
//! The sealed-box implementation is hand-rolled (no new crate): the
//! construction matches libsodium's `crypto_box_seal`:
//!
//! ```text
//! eph_pk, eph_sk = X25519 keypair
//! nonce          = blake2b-192(eph_pk || recipient_pk)      (24 bytes)
//! box            = XChaCha20-Poly1305(key = X25519(eph_sk, recipient_pk),
//!                                    nonce, plaintext)
//! ciphertext     = eph_pk (32 bytes) || box (plaintext.len() + 16)
//! ```
//!
//! Only SHA-256 is available from `sha2` in this crate, so the two
//! primitives that need a hash (X25519 scalar clamping uses no hash, but
//! XChaCha20-Poly1305 needs HChaCha20 + Poly1305 and the nonce uses
//! BLAKE2b-192) are implemented directly below on top of 64-bit arithmetic.

use reqwest::Method;
use zeroize::{Zeroize, Zeroizing};

use crate::github::error::GitHubError;
use crate::github::issue::urlencode_path_segment;
use crate::github::repo::GitHubRepository;

use super::types::{
    ActionsSecretActionJson, ActionsSecretJson, ActionsSecretsJson, GhPublicKey, GhSecret,
    GhSecretsResponse,
};
use super::workflows::base64_decode;
use super::ActionsService;

// ---------------------------------------------------------------------------
// Base64 (standard alphabet, with padding)
// ---------------------------------------------------------------------------

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode bytes as standard base64 (padded).
pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

// ---------------------------------------------------------------------------
// BLAKE2b (only the 24-byte digest is needed for the sealed-box nonce)
// ---------------------------------------------------------------------------

const BLAKE2B_IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

const BLAKE2B_SIGMA: [[usize; 16]; 12] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
];

fn blake2b_g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
    v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
    v[d] = (v[d] ^ v[a]).rotate_right(32);
    v[c] = v[c].wrapping_add(v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(24);
    v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
    v[d] = (v[d] ^ v[a]).rotate_right(16);
    v[c] = v[c].wrapping_add(v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(63);
}

fn blake2b_compress(h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool) {
    let mut v = [0u64; 16];
    v[..8].copy_from_slice(h);
    v[8..16].copy_from_slice(&BLAKE2B_IV);
    // `t` is the byte counter: low 64 bits in v[12], high in v[13].
    v[12] ^= t as u64;
    v[13] ^= (t >> 64) as u64;
    if last {
        v[14] = !v[14];
    }
    let mut m = [0u64; 16];
    for (i, chunk) in block.as_chunks::<8>().0.iter().enumerate() {
        m[i] = u64::from_le_bytes(*chunk);
    }
    for sigma in &BLAKE2B_SIGMA {
        blake2b_g(&mut v, 0, 4, 8, 12, m[sigma[0]], m[sigma[1]]);
        blake2b_g(&mut v, 1, 5, 9, 13, m[sigma[2]], m[sigma[3]]);
        blake2b_g(&mut v, 2, 6, 10, 14, m[sigma[4]], m[sigma[5]]);
        blake2b_g(&mut v, 3, 7, 11, 15, m[sigma[6]], m[sigma[7]]);
        blake2b_g(&mut v, 0, 5, 10, 15, m[sigma[8]], m[sigma[9]]);
        blake2b_g(&mut v, 1, 6, 11, 12, m[sigma[10]], m[sigma[11]]);
        blake2b_g(&mut v, 2, 7, 8, 13, m[sigma[12]], m[sigma[13]]);
        blake2b_g(&mut v, 3, 4, 9, 14, m[sigma[14]], m[sigma[15]]);
    }
    for i in 0..8 {
        h[i] ^= v[i] ^ v[i + 8];
    }
}

/// BLAKE2b digest with `out_len` bytes (1..=64), unkeyed.
pub fn blake2b(input: &[u8], out_len: usize) -> Vec<u8> {
    assert!((1..=64).contains(&out_len));
    let mut h = BLAKE2B_IV;
    h[0] ^= 0x0101_0000 ^ (out_len as u64);
    let mut offset = 0usize;
    let mut t: u128 = 0;
    // Process all blocks except the last one (which is padded and flagged).
    while input.len().saturating_sub(offset) > 128 {
        let block: &[u8; 128] = input[offset..offset + 128]
            .try_into()
            .expect("invariant: slice is exactly 128 bytes");
        t += 128;
        blake2b_compress(&mut h, block, t, false);
        offset += 128;
    }
    let mut last = [0u8; 128];
    let rest = &input[offset..];
    last[..rest.len()].copy_from_slice(rest);
    // The final block is padded and compressed with the byte count including
    // it; the empty input is one zero-padded block with counter 0.
    t += rest.len() as u128;
    blake2b_compress(&mut h, &last, t, true);
    let mut out = Vec::with_capacity(64);
    for word in h {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.truncate(out_len);
    out
}

// ---------------------------------------------------------------------------
// X25519 (RFC 7748) scalar multiplication
// ---------------------------------------------------------------------------

type Fe = [u64; 5]; // radix 2^51

const MASK51: u64 = (1u64 << 51) - 1;

fn fe_from_bytes(b: &[u8; 32]) -> Fe {
    // Radix 2^51: limb i covers bits [51*i, 51*(i+1)).
    let load = |off: usize| -> u64 {
        u64::from_le_bytes(
            b[off..off + 8]
                .try_into()
                .expect("invariant: limb slice is 8 bytes"),
        )
    };
    let mut h = [0u64; 5];
    h[0] = load(0) & MASK51;
    h[1] = (load(6) >> 3) & MASK51;
    h[2] = (load(12) >> 6) & MASK51;
    h[3] = (load(19) >> 1) & MASK51;
    h[4] = (load(24) >> 12) & MASK51;
    h
}

fn fe_to_bytes(h: &Fe) -> [u8; 32] {
    let mut w = [
        h[0] as u128,
        h[1] as u128,
        h[2] as u128,
        h[3] as u128,
        h[4] as u128,
    ];
    for _ in 0..4 {
        for i in 0..4 {
            let c = w[i] >> 51;
            w[i] &= MASK51 as u128;
            w[i + 1] += c;
        }
        let c = w[4] >> 51;
        w[4] &= MASK51 as u128;
        w[0] += c * 19;
    }
    let mut t = [
        w[0] as u64,
        w[1] as u64,
        w[2] as u64,
        w[3] as u64,
        w[4] as u64,
    ];
    // Final reduction mod 2^255 - 19: compute q = floor((h + 19) / 2^255).
    let mut q = (t[0] + 19) >> 51;
    q = (t[1] + q) >> 51;
    q = (t[2] + q) >> 51;
    q = (t[3] + q) >> 51;
    q = (t[4] + q) >> 51;
    t[0] += 19 * q;
    let c = t[0] >> 51;
    t[0] &= MASK51;
    t[1] += c;
    let c = t[1] >> 51;
    t[1] &= MASK51;
    t[2] += c;
    let c = t[2] >> 51;
    t[2] &= MASK51;
    t[3] += c;
    let c = t[3] >> 51;
    t[3] &= MASK51;
    t[4] += c;
    t[4] &= MASK51;
    let mut out = [0u8; 32];
    let mut acc: u128 = 0;
    let mut bits = 0u32;
    let mut idx = 0usize;
    for limb in t {
        acc |= (limb as u128) << bits;
        bits += 51;
        while bits >= 8 && idx < 32 {
            out[idx] = (acc & 0xff) as u8;
            acc >>= 8;
            bits -= 8;
            idx += 1;
        }
    }
    if idx < 32 {
        out[idx] = (acc & 0xff) as u8;
    }
    out
}

fn fe_add(a: &Fe, b: &Fe) -> Fe {
    fe_carry([
        a[0] + b[0],
        a[1] + b[1],
        a[2] + b[2],
        a[3] + b[3],
        a[4] + b[4],
    ])
}

fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    // Signed limbs: subtract and propagate borrows, adding 2^51 (and *19 on
    // wrap) so every limb ends up non-negative in radix 2^51.
    let mut r = [0i128; 5];
    for i in 0..5 {
        r[i] = a[i] as i128 - b[i] as i128;
    }
    for _ in 0..2 {
        for i in 0..4 {
            if r[i] < 0 {
                let borrow = (-r[i] + (1 << 51) - 1) >> 51;
                r[i] += borrow << 51;
                r[i + 1] -= borrow;
            }
            let c = r[i] >> 51;
            r[i] &= MASK51 as i128;
            r[i + 1] += c;
        }
        if r[4] < 0 {
            let borrow = (-r[4] + (1 << 51) - 1) >> 51;
            r[4] += borrow << 51;
            r[0] -= borrow * 19;
        }
        let c = r[4] >> 51;
        r[4] &= MASK51 as i128;
        r[0] += c * 19;
    }
    // r is now non-negative and reduced.
    [
        r[0] as u64,
        r[1] as u64,
        r[2] as u64,
        r[3] as u64,
        r[4] as u64,
    ]
}

fn fe_carry(mut r: Fe) -> Fe {
    // Use u128 intermediates: limbs can briefly exceed 2^64 in fe_sub/fe_mul.
    let mut w = [
        r[0] as u128,
        r[1] as u128,
        r[2] as u128,
        r[3] as u128,
        r[4] as u128,
    ];
    for _ in 0..2 {
        for i in 0..4 {
            let c = w[i] >> 51;
            w[i] &= MASK51 as u128;
            w[i + 1] += c;
        }
        let c = w[4] >> 51;
        w[4] &= MASK51 as u128;
        w[0] += c * 19;
    }
    for i in 0..5 {
        r[i] = w[i] as u64;
    }
    r
}

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let (a0, a1, a2, a3, a4) = (
        a[0] as u128,
        a[1] as u128,
        a[2] as u128,
        a[3] as u128,
        a[4] as u128,
    );
    let (b0, b1, b2, b3, b4) = (
        b[0] as u128,
        b[1] as u128,
        b[2] as u128,
        b[3] as u128,
        b[4] as u128,
    );
    let b1_19 = b1 * 19;
    let b2_19 = b2 * 19;
    let b3_19 = b3 * 19;
    let b4_19 = b4 * 19;
    let mut r = [0u128; 5];
    r[0] = a0 * b0 + a1 * b4_19 + a2 * b3_19 + a3 * b2_19 + a4 * b1_19;
    r[1] = a0 * b1 + a1 * b0 + a2 * b4_19 + a3 * b3_19 + a4 * b2_19;
    r[2] = a0 * b2 + a1 * b1 + a2 * b0 + a3 * b4_19 + a4 * b3_19;
    r[3] = a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + a4 * b4_19;
    r[4] = a0 * b4 + a1 * b3 + a2 * b2 + a3 * b1 + a4 * b0;
    // Reduce to radix 2^51 limbs.
    let mut out = [0u64; 5];
    let mut carry: u128 = 0;
    for i in 0..5 {
        let v = r[i] + carry;
        out[i] = (v & MASK51 as u128) as u64;
        carry = v >> 51;
    }
    out[0] += (carry as u64) * 19;
    fe_carry(out)
}

fn fe_sq(a: &Fe) -> Fe {
    fe_mul(a, a)
}

fn fe_mul_a24(a: &Fe) -> Fe {
    // a24 = 121665 (the RFC 7748 constant (A-2)/4).
    let mut r = [0u128; 5];
    for i in 0..5 {
        r[i] = (a[i] as u128) * 121665;
    }
    let mut out = [0u64; 5];
    let mut carry: u128 = 0;
    for i in 0..5 {
        let v = r[i] + carry;
        out[i] = (v & MASK51 as u128) as u64;
        carry = v >> 51;
    }
    out[0] += (carry as u64) * 19;
    fe_carry(out)
}

fn fe_invert(a: &Fe) -> Fe {
    // a^(p-2), p - 2 = 2^255 - 21 = 0x7fff...ffeb.
    let mut result = fe_from_bytes(&{
        let mut one = [0u8; 32];
        one[0] = 1;
        one
    });
    let mut base = *a;
    let mut exp = [0xffu8; 32];
    exp[0] = 0xeb;
    exp[31] = 0x7f;
    for byte in exp {
        for bit in 0..8 {
            if (byte >> bit) & 1 == 1 {
                result = fe_mul(&result, &base);
            }
            base = fe_sq(&base);
        }
    }
    result
}

/// X25519 scalar multiplication (RFC 7748).
pub fn x25519(scalar: &[u8; 32], u: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let x1 = fe_from_bytes(u);
    let one = fe_from_bytes(&{
        let mut o = [0u8; 32];
        o[0] = 1;
        o
    });
    let mut x2 = one;
    let mut z2 = [0u64; 5];
    let mut x3 = x1;
    let mut z3 = one;
    let mut swap = 0u8;
    for t in (0..255).rev() {
        let k_t = (k[t / 8] >> (t % 8)) & 1;
        swap ^= k_t;
        if swap == 1 {
            std::mem::swap(&mut x2, &mut x3);
            std::mem::swap(&mut z2, &mut z3);
        }
        swap = k_t;
        // RFC 7748 §5 ladder step:
        //   A  = x2 + z2;  AA = A^2
        //   B  = x2 - z2;  BB = B^2
        //   E  = AA - BB
        //   C  = x3 + z3;  D = x3 - z3
        //   DA = D * A;    CB = C * B
        //   x3 = (DA + CB)^2
        //   z3 = x1 * (DA - CB)^2
        //   x2 = AA * BB
        //   z2 = E * (AA + a24 * E)
        let a = fe_add(&x2, &z2);
        let aa = fe_sq(&a);
        let b = fe_sub(&x2, &z2);
        let bb = fe_sq(&b);
        let e = fe_sub(&aa, &bb);
        let c = fe_add(&x3, &z3);
        let d = fe_sub(&x3, &z3);
        let da = fe_mul(&d, &a);
        let cb = fe_mul(&c, &b);
        x3 = fe_sq(&fe_add(&da, &cb));
        z3 = fe_mul(&x1, &fe_sq(&fe_sub(&da, &cb)));
        x2 = fe_mul(&aa, &bb);
        z2 = fe_mul(&e, &fe_add(&aa, &fe_mul_a24(&e)));
    }
    if swap == 1 {
        std::mem::swap(&mut x2, &mut x3);
        std::mem::swap(&mut z2, &mut z3);
    }
    let inv = fe_invert(&z2);
    fe_to_bytes(&fe_mul(&x2, &inv))
}

/// X25519 public key for a secret scalar.
pub fn x25519_base(scalar: &[u8; 32]) -> [u8; 32] {
    let mut u = [0u8; 32];
    u[0] = 9;
    x25519(scalar, &u)
}

// ---------------------------------------------------------------------------
// XChaCha20-Poly1305
// ---------------------------------------------------------------------------

fn chacha_quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(7);
}

fn chacha_rounds(s: &mut [u32; 16]) {
    for _ in 0..10 {
        chacha_quarter_round(s, 0, 4, 8, 12);
        chacha_quarter_round(s, 1, 5, 9, 13);
        chacha_quarter_round(s, 2, 6, 10, 14);
        chacha_quarter_round(s, 3, 7, 11, 15);
        chacha_quarter_round(s, 0, 5, 10, 15);
        chacha_quarter_round(s, 1, 6, 11, 12);
        chacha_quarter_round(s, 2, 7, 8, 13);
        chacha_quarter_round(s, 3, 4, 9, 14);
    }
}

fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes(
        b[..4]
            .try_into()
            .expect("invariant: le_u32 slice is 4 bytes"),
    )
}

fn chacha_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        state[4 + i] = le_u32(&key[i * 4..]);
    }
    state[12] = counter;
    for i in 0..3 {
        state[13 + i] = le_u32(&nonce[i * 4..]);
    }
    let mut working = state;
    chacha_rounds(&mut working);
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[i * 4..i * 4 + 4].copy_from_slice(&working[i].wrapping_add(state[i]).to_le_bytes());
    }
    out
}

fn hchacha20(key: &[u8; 32], nonce16: &[u8; 16]) -> [u8; 32] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        state[4 + i] = le_u32(&key[i * 4..]);
    }
    for i in 0..4 {
        state[12 + i] = le_u32(&nonce16[i * 4..]);
    }
    chacha_rounds(&mut state);
    let mut out = [0u8; 32];
    for i in 0..4 {
        out[i * 4..i * 4 + 4].copy_from_slice(&state[i].to_le_bytes());
        out[16 + i * 4..16 + i * 4 + 4].copy_from_slice(&state[12 + i].to_le_bytes());
    }
    out
}

fn chacha20_xor(key: &[u8; 32], nonce: &[u8; 12], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut counter = 1u32; // counter 0 is reserved for Poly1305 key
    for chunk in data.chunks(64) {
        let block = chacha_block(key, counter, nonce);
        for (i, b) in chunk.iter().enumerate() {
            out.push(b ^ block[i]);
        }
        counter = counter.wrapping_add(1);
    }
    out
}

/// Poly1305 MAC (one-time authenticator), 16-byte tag.
pub fn poly1305(key: &[u8; 32], msg: &[u8]) -> [u8; 16] {
    // Use 26-bit limbs (radix 2^26) over a 130-bit accumulator.
    // Clamp r per RFC 8439: zero the top 4 bits of bytes 3,7,11,15 and the
    // bottom 2 bits of bytes 4,8,12.
    let mut rk = [0u8; 16];
    rk.copy_from_slice(&key[..16]);
    rk[3] &= 15;
    rk[7] &= 15;
    rk[11] &= 15;
    rk[15] &= 15;
    rk[4] &= 252;
    rk[8] &= 252;
    rk[12] &= 252;
    let r0 = (le_u32(&rk[0..]) & 0x3ff_ffff) as u64;
    let r1 = ((le_u32(&rk[3..]) >> 2) & 0x3ff_ffff) as u64;
    let r2 = ((le_u32(&rk[6..]) >> 4) & 0x3ff_ffff) as u64;
    let r3 = ((le_u32(&rk[9..]) >> 6) & 0x3ff_ffff) as u64;
    let r4 = ((le_u32(&rk[12..]) >> 8) & 0x3ff_ffff) as u64;
    let (s1, s2, s3, s4) = (r1 * 5, r2 * 5, r3 * 5, r4 * 5);

    let h0 = 0u64;
    let h1 = 0u64;
    let h2 = 0u64;
    let h3 = 0u64;
    let h4 = 0u64;

    let process_block = |block: &[u8], hibit: u64, h: &mut [u64; 5]| {
        let (mut h0, mut h1, mut h2, mut h3, mut h4) = (h[0], h[1], h[2], h[3], h[4]);
        let t0 = le_u32(&block[0..]) as u64;
        let t1 = le_u32(&block[3..]) as u64;
        let t2 = le_u32(&block[6..]) as u64;
        let t3 = le_u32(&block[9..]) as u64;
        let t4 = le_u32(&block[12..]) as u64;
        h0 += t0 & 0x3ff_ffff;
        h1 += (t1 >> 2) & 0x3ff_ffff;
        h2 += (t2 >> 4) & 0x3ff_ffff;
        h3 += (t3 >> 6) & 0x3ff_ffff;
        h4 += (t4 >> 8) | hibit;

        let d0 = h0 * r0 + h1 * s4 + h2 * s3 + h3 * s2 + h4 * s1;
        let mut d1 = h0 * r1 + h1 * r0 + h2 * s4 + h3 * s3 + h4 * s2;
        let mut d2 = h0 * r2 + h1 * r1 + h2 * r0 + h3 * s4 + h4 * s3;
        let mut d3 = h0 * r3 + h1 * r2 + h2 * r1 + h3 * r0 + h4 * s4;
        let mut d4 = h0 * r4 + h1 * r3 + h2 * r2 + h3 * r1 + h4 * r0;

        let mut c = d0 >> 26;
        h0 = d0 & 0x3ff_ffff;
        d1 += c;
        c = d1 >> 26;
        h1 = d1 & 0x3ff_ffff;
        d2 += c;
        c = d2 >> 26;
        h2 = d2 & 0x3ff_ffff;
        d3 += c;
        c = d3 >> 26;
        h3 = d3 & 0x3ff_ffff;
        d4 += c;
        c = d4 >> 26;
        h4 = d4 & 0x3ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x3ff_ffff;
        h1 += c;
        h[0] = h0;
        h[1] = h1;
        h[2] = h2;
        h[3] = h3;
        h[4] = h4;
    };

    let mut acc = [h0, h1, h2, h3, h4];
    let mut offset = 0usize;
    while offset < msg.len() {
        let chunk = &msg[offset..(offset + 16).min(msg.len())];
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        // Every full 16-byte block carries the implicit 2^128 bit (bit 24 of
        // the fifth 26-bit limb). A short final block has an explicit 1 byte
        // appended instead and no hibit.
        let hibit = if chunk.len() == 16 { 1u64 << 24 } else { 0 };
        if chunk.len() < 16 {
            block[chunk.len()] = 1;
        }
        process_block(&block, hibit, &mut acc);
        offset += 16;
    }
    if msg.is_empty() {
        // Empty message: the accumulator stays zero and only the pad is added.
    }
    let (mut h0, mut h1, mut h2, mut h3, mut h4) = (acc[0], acc[1], acc[2], acc[3], acc[4]);

    // Finalize: full carry chain.
    let mut c = h1 >> 26;
    h1 &= 0x3ff_ffff;
    h2 += c;
    c = h2 >> 26;
    h2 &= 0x3ff_ffff;
    h3 += c;
    c = h3 >> 26;
    h3 &= 0x3ff_ffff;
    h4 += c;
    c = h4 >> 26;
    h4 &= 0x3ff_ffff;
    h0 += c * 5;
    c = h0 >> 26;
    h0 &= 0x3ff_ffff;
    h1 += c;

    // Compute h + -p
    let mut g0 = h0 + 5;
    c = g0 >> 26;
    g0 &= 0x3ff_ffff;
    let mut g1 = h1 + c;
    c = g1 >> 26;
    g1 &= 0x3ff_ffff;
    let mut g2 = h2 + c;
    c = g2 >> 26;
    g2 &= 0x3ff_ffff;
    let mut g3 = h3 + c;
    c = g3 >> 26;
    g3 &= 0x3ff_ffff;
    let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);

    // Select h if h < p, else g.
    let mask = (g4 >> 63).wrapping_sub(1); // all ones when g4 did not borrow (h >= p)
    g0 &= mask;
    g1 &= mask;
    g2 &= mask;
    g3 &= mask;
    let g4 = g4 & mask;
    let nmask = !mask;
    h0 = (h0 & nmask) | g0;
    h1 = (h1 & nmask) | g1;
    h2 = (h2 & nmask) | g2;
    h3 = (h3 & nmask) | g3;
    h4 = (h4 & nmask) | g4;

    // h = h % 2^128
    let f0 = ((h0) | (h1 << 26)) & 0xffff_ffff;
    let f1 = ((h1 >> 6) | (h2 << 20)) & 0xffff_ffff;
    let f2 = ((h2 >> 12) | (h3 << 14)) & 0xffff_ffff;
    let f3 = ((h3 >> 18) | (h4 << 8)) & 0xffff_ffff;

    // mac = (h + pad) % 2^128
    let k0 = le_u32(&key[16..]) as u64;
    let k1 = le_u32(&key[20..]) as u64;
    let k2 = le_u32(&key[24..]) as u64;
    let k3 = le_u32(&key[28..]) as u64;
    let mut f = f0 + k0;
    let out0 = (f & 0xffff_ffff) as u32;
    f = f1 + k1 + (f >> 32);
    let out1 = (f & 0xffff_ffff) as u32;
    f = f2 + k2 + (f >> 32);
    let out2 = (f & 0xffff_ffff) as u32;
    f = f3 + k3 + (f >> 32);
    let out3 = (f & 0xffff_ffff) as u32;
    let mut tag = [0u8; 16];
    tag[0..4].copy_from_slice(&out0.to_le_bytes());
    tag[4..8].copy_from_slice(&out1.to_le_bytes());
    tag[8..12].copy_from_slice(&out2.to_le_bytes());
    tag[12..16].copy_from_slice(&out3.to_le_bytes());
    tag
}

fn poly1305_key_generate(key: &[u8; 32], nonce: &[u8; 12]) -> [u8; 32] {
    let block = chacha_block(key, 0, nonce);
    let mut k = [0u8; 32];
    k.copy_from_slice(&block[..32]);
    k
}

/// XChaCha20-Poly1305 AEAD encryption (returns ciphertext || 16-byte tag).
pub fn xchacha20poly1305_encrypt(key: &[u8; 32], nonce24: &[u8; 24], plaintext: &[u8]) -> Vec<u8> {
    let mut nonce16 = [0u8; 16];
    nonce16.copy_from_slice(&nonce24[..16]);
    let subkey = hchacha20(key, &nonce16);
    let mut nonce12 = [0u8; 12];
    nonce12[4..].copy_from_slice(&nonce24[16..]);
    let ciphertext = chacha20_xor(&subkey, &nonce12, plaintext);
    let poly_key = poly1305_key_generate(&subkey, &nonce12);
    // AEAD MAC data (RFC 8439 §2.8): AAD (empty → nothing, padded to 16),
    // ciphertext, pad to 16, 8-byte AAD length, 8-byte ciphertext length.
    let mut mac_data = Vec::with_capacity(ciphertext.len() + 32);
    mac_data.extend_from_slice(&ciphertext);
    let pad = (16 - ciphertext.len() % 16) % 16;
    mac_data.extend(std::iter::repeat_n(0u8, pad));
    mac_data.extend_from_slice(&(0u64).to_le_bytes()); // AAD len
    mac_data.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    let tag = poly1305(&poly_key, &mac_data);
    let mut out = ciphertext;
    out.extend_from_slice(&tag);
    out
}

/// XChaCha20-Poly1305 AEAD decryption (verifies the tag). Used by tests and
/// callers that need to verify a sealed payload.
pub fn xchacha20poly1305_decrypt(
    key: &[u8; 32],
    nonce24: &[u8; 24],
    sealed: &[u8],
) -> Option<Vec<u8>> {
    if sealed.len() < 16 {
        return None;
    }
    let (ciphertext, tag) = sealed.split_at(sealed.len() - 16);
    let mut nonce16 = [0u8; 16];
    nonce16.copy_from_slice(&nonce24[..16]);
    let subkey = hchacha20(key, &nonce16);
    let mut nonce12 = [0u8; 12];
    nonce12[4..].copy_from_slice(&nonce24[16..]);
    let poly_key = poly1305_key_generate(&subkey, &nonce12);
    let mut mac_data = Vec::with_capacity(ciphertext.len() + 32);
    mac_data.extend_from_slice(ciphertext);
    let pad = (16 - ciphertext.len() % 16) % 16;
    mac_data.extend(std::iter::repeat_n(0u8, pad));
    mac_data.extend_from_slice(&(0u64).to_le_bytes());
    mac_data.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    let expected = poly1305(&poly_key, &mac_data);
    if !constant_time_eq(&expected, tag) {
        return None;
    }
    Some(chacha20_xor(&subkey, &nonce12, ciphertext))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Open a sealed-box ciphertext (for tests and verification). Returns `None`
/// on authentication failure.
pub fn seal_open(
    recipient_sk: &[u8; 32],
    recipient_pk: &[u8; 32],
    sealed: &[u8],
) -> Option<Vec<u8>> {
    if sealed.len() < 32 + 16 {
        return None;
    }
    let (eph_pk_bytes, boxed) = sealed.split_at(32);
    let eph_pk: [u8; 32] = eph_pk_bytes.try_into().ok()?;
    let shared = Zeroizing::new(x25519(recipient_sk, &eph_pk));
    let mut nonce_input = Vec::with_capacity(64);
    nonce_input.extend_from_slice(&eph_pk);
    nonce_input.extend_from_slice(recipient_pk);
    let nonce_vec = blake2b(&nonce_input, 24);
    nonce_input.zeroize();
    let nonce: [u8; 24] = nonce_vec.try_into().ok()?;
    xchacha20poly1305_decrypt(&shared, &nonce, boxed)
}

/// libsodium `crypto_box_seal` encryption to a recipient's X25519 public key.
///
/// Returns `ephemeral_pk (32) || box (plaintext + 16-byte tag)`.
pub fn seal_secret(recipient_pk: &[u8; 32], plaintext: &[u8], ephemeral_sk: &[u8; 32]) -> Vec<u8> {
    let eph_pk = x25519_base(ephemeral_sk);
    let shared = x25519(ephemeral_sk, recipient_pk);
    let mut nonce_input = Vec::with_capacity(64);
    nonce_input.extend_from_slice(&eph_pk);
    nonce_input.extend_from_slice(recipient_pk);
    let nonce_vec = blake2b(&nonce_input, 24);
    nonce_input.zeroize();
    let nonce: [u8; 24] = nonce_vec
        .try_into()
        .expect("invariant: blake2b output length is 24");
    // The derived shared secret is wiped when it goes out of scope.
    let shared = Zeroizing::new(shared);
    let boxed = xchacha20poly1305_encrypt(&shared, &nonce, plaintext);
    let mut out = Vec::with_capacity(32 + boxed.len());
    out.extend_from_slice(&eph_pk);
    out.extend_from_slice(&boxed);
    out
}

/// Generate 32 cryptographically secure random bytes from the operating
/// system via `getrandom` (works on Unix, Windows and other platforms; there
/// is no time/PID fallback).
fn random_bytes_32() -> Result<[u8; 32], GitHubError> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|e| GitHubError::Validation {
        status: 0,
        message: format!("operating system random number generator failed: {e}"),
    })?;
    Ok(buf)
}

/// Validate a secret name against GitHub's rules: `[A-Za-z_][A-Za-z0-9_]*`,
/// max 100 characters, must not start with `GITHUB_`.
pub fn validate_secret_name(name: &str) -> Result<(), GitHubError> {
    let n = name.trim();
    if n.is_empty() {
        return Err(GitHubError::Validation {
            status: 0,
            message: "secret name must not be empty".into(),
        });
    }
    if n.len() > 100 {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!("secret name {n:?} is too long (max 100 characters)"),
        });
    }
    let mut chars = n.chars();
    let first = chars
        .next()
        .expect("invariant: empty name was rejected above");
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!(
                "invalid secret name {n:?}: use letters, digits and underscores, starting with a letter or underscore"
            ),
        });
    }
    if n.to_ascii_uppercase().starts_with("GITHUB_") {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!("secret name {n:?} must not start with GITHUB_ (reserved by GitHub)"),
        });
    }
    Ok(())
}

fn secret_to_json(s: &GhSecret) -> ActionsSecretJson {
    ActionsSecretJson {
        name: s.name.clone(),
        created_at: s.created_at.clone(),
        updated_at: s.updated_at.clone(),
    }
}

impl ActionsService {
    /// List repository secrets (names + timestamps only).
    pub async fn list_secrets(
        &self,
        repo: &GitHubRepository,
    ) -> Result<ActionsSecretsJson, GitHubError> {
        let path = self.repo_path(repo, "/actions/secrets");
        let mut all: Vec<GhSecret> = Vec::new();
        let mut page = 1u32;
        loop {
            let query = vec![
                ("per_page".to_string(), "100".to_string()),
                ("page".to_string(), page.to_string()),
            ];
            let resp: GhSecretsResponse = self.client.get_json(&path, &query).await?;
            let received = resp.secrets.len();
            all.extend(resp.secrets);
            if received < 100 || (resp.total_count as usize) <= all.len() {
                break;
            }
            page += 1;
            if page > 1000 {
                break;
            }
        }
        let items: Vec<ActionsSecretJson> = all.iter().map(secret_to_json).collect();
        Ok(ActionsSecretsJson {
            repository: repo.full_name(),
            count: items.len(),
            items,
        })
    }

    /// Fetch the repository's current sealed-box public key.
    pub async fn public_key(&self, repo: &GitHubRepository) -> Result<GhPublicKey, GitHubError> {
        let path = self.repo_path(repo, "/actions/secrets/public-key");
        self.client.get_json(&path, &[]).await
    }

    /// Set (create or update) a repository secret.
    ///
    /// The plaintext value is sealed with the repository public key
    /// (`libsodium crypto_box_seal`) and only the base64 ciphertext is sent
    /// to GitHub. The returned JSON never contains the value.
    pub async fn set_secret(
        &self,
        repo: &GitHubRepository,
        name: &str,
        value: &str,
    ) -> Result<ActionsSecretActionJson, GitHubError> {
        let name = name.trim();
        validate_secret_name(name)?;
        if value.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "secret value must not be empty".into(),
            });
        }
        let key = self.public_key(repo).await?;
        let key_bytes = base64_decode(key.key.trim()).ok_or_else(|| GitHubError::Validation {
            status: 0,
            message: "GitHub returned an invalid public key (not base64)".into(),
        })?;
        let pk: [u8; 32] =
            key_bytes
                .as_slice()
                .try_into()
                .map_err(|_| GitHubError::Validation {
                    status: 0,
                    message:
                        "GitHub returned a public key with an unexpected length (expected 32 bytes)"
                            .into(),
                })?;
        let ephemeral = Zeroizing::new(random_bytes_32()?);
        // Copy the plaintext into a buffer that is wiped when it goes out of
        // scope; `value` itself is owned by the caller.
        let plaintext = Zeroizing::new(value.as_bytes().to_vec());
        let sealed = seal_secret(&pk, &plaintext, &ephemeral);
        let encrypted_value = base64_encode(&sealed);
        let path = self.repo_path(
            repo,
            &format!("/actions/secrets/{}", urlencode_path_segment(name)),
        );
        // PUT with { encrypted_value, key_id } → 201 (created) / 204 (updated).
        let body = serde_json::json!({
            "encrypted_value": encrypted_value,
            "key_id": key.key_id,
        });
        self.client
            .send_with_body(Method::PUT, &path, &body)
            .await?;
        Ok(ActionsSecretActionJson {
            repository: repo.full_name(),
            action: "set".into(),
            name: name.to_string(),
            ok: true,
            updated: true,
            message: Some(format!("secret {name} stored (value is never displayed)")),
        })
    }

    /// Delete a repository secret (`DELETE .../secrets/{name}`, 204).
    pub async fn delete_secret(
        &self,
        repo: &GitHubRepository,
        name: &str,
    ) -> Result<ActionsSecretActionJson, GitHubError> {
        let name = name.trim();
        validate_secret_name(name)?;
        let path = self.repo_path(
            repo,
            &format!("/actions/secrets/{}", urlencode_path_segment(name)),
        );
        self.client.send_no_content(Method::DELETE, &path).await?;
        Ok(ActionsSecretActionJson {
            repository: repo.full_name(),
            action: "deleted".into(),
            name: name.to_string(),
            ok: true,
            updated: false,
            message: Some(format!("secret {name} deleted")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_to_bytes(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn base64_roundtrip() {
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(base64_decode(&base64_encode(&bytes)).unwrap(), bytes);
    }

    #[test]
    fn blake2b_vectors() {
        // RFC 7693 / reference BLAKE2b-512 of empty string and "abc".
        assert_eq!(
            hex::encode(blake2b(b"", 64)),
            "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce"
        );
        assert_eq!(
            hex::encode(blake2b(b"abc", 64)),
            "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923"
        );
        // BLAKE2b-192 ("abc" / "") — the parameter block differs from
        // BLAKE2b-512, so these digests are not prefixes of the 512-bit ones.
        assert_eq!(
            hex::encode(blake2b(b"abc", 24)),
            "56a17e38cc371a46b12c32f18e0c61de2a84e9c2555b114e"
        );
        assert_eq!(
            hex::encode(blake2b(b"", 24)),
            "ab3b5331a7135ed50d0f182d026e60abdb3646fd51bcf8a3"
        );
    }

    #[test]
    fn poly1305_vectors() {
        let key: [u8; 32] = std::array::from_fn(|i| i as u8);
        let cases: [(&[u8], &str); 6] = [
            (b"", "101112131415161718191a1b1c1d1e1f"),
            (b"a", "2972d5389cff62c6298df053b71a7ee1"),
            (b"hello poly1305", "7ab13fb20d79a2fd7895f260feeb9b63"),
            (b"0123456789abcdef", "2142c05ddaf56f087f9339303a178749"),
            (b"0123456789abcdefX", "b4caa59b56ce57b52679071dfa1e5ce2"),
            (
                &(0..100u8).collect::<Vec<u8>>(),
                "2c48db4b08964d7e67950fbd89760c4d",
            ),
        ];
        for (msg, expected) in cases {
            assert_eq!(
                hex::encode(poly1305(&key, msg)),
                expected,
                "msg len {}",
                msg.len()
            );
        }
    }

    #[test]
    fn xchacha20poly1305_reference_vector() {
        // Generated with PyCryptodome ChaCha20_Poly1305 (24-byte nonce).
        let key = [7u8; 32];
        let nonce = [9u8; 24];
        let sealed = xchacha20poly1305_encrypt(&key, &nonce, b"super secret token value");
        assert_eq!(
            hex::encode(&sealed),
            "cd0792ef0e8a0a0797606d48480768804f9d97ec210de88475c84fd2efb559f64bf673833ca83854"
        );
    }

    #[test]
    fn x25519_rfc7748_vector() {
        // RFC 7748 §6.1 test vector.
        let alice_sk: [u8; 32] =
            hex_to_bytes("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a")
                .try_into()
                .unwrap();
        let alice_pk = x25519_base(&alice_sk);
        assert_eq!(
            hex::encode(alice_pk),
            "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"
        );
        let bob_sk: [u8; 32] =
            hex_to_bytes("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb")
                .try_into()
                .unwrap();
        let bob_pk = x25519_base(&bob_sk);
        assert_eq!(
            hex::encode(bob_pk),
            "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f"
        );
        let shared_ab = x25519(&alice_sk, &bob_pk);
        let shared_ba = x25519(&bob_sk, &alice_pk);
        assert_eq!(shared_ab, shared_ba);
        assert_eq!(
            hex::encode(shared_ab),
            "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742"
        );
    }

    #[test]
    fn xchacha20poly1305_roundtrip_and_tamper() {
        let key = [7u8; 32];
        let nonce = [9u8; 24];
        let msg = b"super secret token value";
        let sealed = xchacha20poly1305_encrypt(&key, &nonce, msg);
        assert_eq!(sealed.len(), msg.len() + 16);
        let opened = xchacha20poly1305_decrypt(&key, &nonce, &sealed).unwrap();
        assert_eq!(opened, msg);
        let mut tampered = sealed.clone();
        tampered[0] ^= 1;
        assert!(xchacha20poly1305_decrypt(&key, &nonce, &tampered).is_none());
    }

    #[test]
    fn sealed_box_roundtrip() {
        let recipient_sk = [11u8; 32];
        let recipient_pk = x25519_base(&recipient_sk);
        let ephemeral_sk = [22u8; 32];
        let sealed = seal_secret(&recipient_pk, b"ghp_example_value", &ephemeral_sk);
        assert_eq!(sealed.len(), 32 + b"ghp_example_value".len() + 16);
        let opened = seal_open(&recipient_sk, &recipient_pk, &sealed).unwrap();
        assert_eq!(opened, b"ghp_example_value");
        // Wrong recipient cannot open.
        let other_sk = [33u8; 32];
        assert!(seal_open(&other_sk, &x25519_base(&other_sk), &sealed).is_none());
    }

    #[test]
    fn secret_name_validation() {
        assert!(validate_secret_name("API_TOKEN").is_ok());
        assert!(validate_secret_name("_private_1").is_ok());
        assert!(validate_secret_name("").is_err());
        assert!(validate_secret_name("1BAD").is_err());
        assert!(validate_secret_name("BAD-NAME").is_err());
        assert!(validate_secret_name("GITHUB_TOKEN").is_err());
        assert!(validate_secret_name(&"A".repeat(101)).is_err());
    }

    #[test]
    fn test_random_bytes_32_uses_os_entropy() {
        // SEC-04: ephemeral keys come from the OS CSPRNG (getrandom), never
        // from a time/PID fallback: two draws must differ and not be zero.
        let a = random_bytes_32().unwrap();
        let b = random_bytes_32().unwrap();
        assert_ne!(a, b, "two draws from the OS RNG must differ");
        assert_ne!(a, [0u8; 32]);
        assert_ne!(b, [0u8; 32]);
    }

    #[test]
    fn test_seal_secret_roundtrip_after_getrandom() {
        // SEC-04: the sealed-box construction still round-trips with keys
        // produced by the OS RNG.
        let recipient_sk = random_bytes_32().unwrap();
        let recipient_pk = x25519_base(&recipient_sk);
        let ephemeral_sk = Zeroizing::new(random_bytes_32().unwrap());
        let sealed = seal_secret(&recipient_pk, b"super-secret-value", &ephemeral_sk);
        let opened = seal_open(&recipient_sk, &recipient_pk, &sealed).unwrap();
        assert_eq!(opened, b"super-secret-value");
    }
}
