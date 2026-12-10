// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The Merkle tree hash of RFC 6962 section 2.1 over SHA-256, which a head
//! checkpoint signs over every active chain head (`docs/architecture.md`
//! section 8.5).
//!
//! A leaf hashes as `SHA-256(0x00 || leaf)` and a node as
//! `SHA-256(0x01 || left || right)`; a list of `n > 1` leaves splits at
//! `k`, the largest power of two smaller than `n`, and the empty list hashes
//! as `SHA-256()`.

use sha2::{Digest as _, Sha256};

/// The leaf hash prefix (RFC 6962 section 2.1).
const LEAF: u8 = 0x00;

/// The node hash prefix (RFC 6962 section 2.1).
const NODE: u8 = 0x01;

/// Returns the Merkle tree hash of `leaves`, in their order.
#[must_use]
pub fn root<L: AsRef<[u8]>>(leaves: &[L]) -> [u8; 32] {
    match leaves {
        [] => Sha256::digest([]).into(),
        [leaf] => {
            let mut hasher = Sha256::new();
            hasher.update([LEAF]);
            hasher.update(leaf.as_ref());
            hasher.finalize().into()
        }
        _ => {
            let (left, right) = leaves.split_at(split(leaves.len()));
            let mut hasher = Sha256::new();
            hasher.update([NODE]);
            hasher.update(root(left));
            hasher.update(root(right));
            hasher.finalize().into()
        }
    }
}

/// The largest power of two smaller than `n`, for `n > 1`.
fn split(n: usize) -> usize {
    let mut k: usize = 1;
    while k.checked_mul(2).is_some_and(|double| double < n) {
        k *= 2;
    }
    k
}

#[cfg(test)]
mod tests {
    use super::root;

    fn hex(bytes: [u8; 32]) -> String {
        hex::encode(bytes)
    }

    #[test]
    fn the_empty_tree_is_the_hash_of_nothing() {
        let empty: [&[u8]; 0] = [];
        assert_eq!(
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            hex(root(&empty)),
            "MTH of no leaves is SHA-256 of nothing"
        );
    }

    // NOTE: the vectors are the eight leaves and roots of the Certificate Transparency test suite (RFC 6962 section 2.1).
    const LEAVES: [&str; 8] = [
        "",
        "00",
        "10",
        "2021",
        "3031",
        "40414243",
        "5051525354555657",
        "606162636465666768696a6b6c6d6e6f",
    ];

    const ROOTS: [&str; 8] = [
        "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d",
        "fac54203e7cc696cf0dfcb42c92a1d9dbaf70ad9e621f4bd8d98662f00e3c125",
        "aeb6bcfe274b70a14fb067a5e5578264db0fa9b51af5e0ba159158f329e06e77",
        "d37ee418976dd95753c1c73862b9398fa2a2cf9b4ff0fdfe8b30cd95209614b7",
        "4e3bbb1f7b478dcfe71fb631631519a3bca12c9aefca1612bfce4c13a86264d4",
        "76e67dadbcdf1e10e1b74ddc608abd2f98dfb16fbce75277b5232a127f2087ef",
        "ddb89be403809e325750d3d263cd78929c2942b7942a34b77e122c9594a74c8c",
        "5dc9da79a70659a9ad559cb701ded9a2ab9d823aad2f4960cfe370eff4604328",
    ];

    #[test]
    fn the_roots_agree_with_the_certificate_transparency_vectors() {
        let leaves: Vec<Vec<u8>> = LEAVES
            .iter()
            .map(|leaf| hex::decode(leaf).unwrap())
            .collect();
        for (count, expected) in ROOTS.iter().enumerate() {
            assert_eq!(
                *expected,
                hex(root(&leaves[..=count])),
                "the root of the first {} leaves",
                count + 1
            );
        }
    }
}
