// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The rows a list shows on one page: one of the sizes the library's data
//! table offers a reader (`pageSizes` of `@ferrohealth/ui`).

use serde::Serialize;

/// The rows one page of a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PageSize(u16);

impl PageSize {
    /// The sizes a reader picks from.
    pub const SIZES: [u16; 3] = [25, 50, 100];

    /// The size `text` names, `None` for any number outside [`Self::SIZES`].
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        text.parse()
            .ok()
            .filter(|size| Self::SIZES.contains(size))
            .map(Self)
    }

    /// The rows of a page.
    #[must_use]
    pub const fn rows(self) -> u16 {
        self.0
    }
}

impl Default for PageSize {
    fn default() -> Self {
        Self(25)
    }
}

#[cfg(test)]
mod tests {
    use super::PageSize;

    #[test]
    fn a_size_is_one_the_table_offers() {
        for size in PageSize::SIZES {
            assert_eq!(
                Some(size),
                PageSize::named(&size.to_string()).map(PageSize::rows)
            );
        }
        for text in ["0", "10", "200", "25.0", "", "many"] {
            assert_eq!(None, PageSize::named(text), "{text}");
        }
        assert_eq!(25, PageSize::default().rows());
    }
}
