// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The sort the operator API's lists and the REST API's artefact list
//! take (`docs/architecture.md` section 12).
//!
//! Each list sorts by one key of its own closed set, named by the query
//! parameter [`SORT`], in the direction [`ORDER`] names, and refuses a key
//! or a direction outside them. A list whose request names no sort takes
//! its [`Key::DEFAULT`]. No specification governs the sort of either API:
//! our own design.

use std::fmt;

/// The query parameter that names the key a list sorts by.
pub const SORT: &str = "sort";

/// The query parameter that names the direction of the sort.
pub const ORDER: &str = "order";

/// The direction of a sort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    /// Smallest first.
    #[default]
    Ascending,
    /// Largest first.
    Descending,
}

impl Direction {
    /// Both directions, as [`ORDER`] names them.
    pub const ALL: [Self; 2] = [Self::Ascending, Self::Descending];

    /// The value of [`ORDER`] that names the direction.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ascending => "asc",
            Self::Descending => "desc",
        }
    }

    /// The direction `text` names, if it names one.
    #[must_use]
    pub fn named(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|direction| direction.as_str() == text)
    }
}

/// The closed set of keys one list sorts by.
pub trait Key: Copy + Eq + fmt::Debug + 'static {
    /// Every key, in the order the `OpenAPI` document names them.
    const ALL: &'static [Self];

    /// The sort of a request that names none.
    const DEFAULT: Sort<Self>;

    /// The value of [`SORT`] that names the key.
    fn as_str(self) -> &'static str;

    /// The key `text` names, if the list sorts by it.
    #[must_use]
    fn named(text: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|key| key.as_str() == text)
    }
}

/// The key a list is sorted by and its direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort<K> {
    /// The key.
    pub key: K,
    /// The direction.
    pub direction: Direction,
}

impl<K: Key> Sort<K> {
    /// The sort the values of [`SORT`] and [`ORDER`] name.
    ///
    /// With no key the list's default key is sorted, in the direction
    /// `order` names or the default's own; a key with no order sorts
    /// ascending.
    ///
    /// # Errors
    ///
    /// [`SortError::Key`] for a key the list does not sort by and
    /// [`SortError::Order`] for an order that names no direction.
    pub fn read(key: Option<&str>, order: Option<&str>) -> Result<Self, SortError> {
        let direction = order
            .map(|order| Direction::named(order).ok_or(SortError::Order))
            .transpose()?;
        match key {
            None => Ok(Self {
                key: K::DEFAULT.key,
                direction: direction.unwrap_or(K::DEFAULT.direction),
            }),
            Some(key) => Ok(Self {
                key: K::named(key).ok_or(SortError::Key)?,
                direction: direction.unwrap_or_default(),
            }),
        }
    }

    /// The sort as the query parameters that name it.
    #[must_use]
    pub fn pairs(self) -> [(&'static str, &'static str); 2] {
        [(SORT, self.key.as_str()), (ORDER, self.direction.as_str())]
    }
}

/// Why a sort does not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SortError {
    /// The key is none the list sorts by.
    Key,
    /// The order names no direction.
    Order,
}

impl fmt::Display for SortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Key => "sort names no key this list sorts by",
            Self::Order => "order is asc or desc",
        })
    }
}

impl std::error::Error for SortError {}

/// Declares a list's closed key set as an enum with its [`Key`] impl.
macro_rules! keys {
    (
        $(#[$meta:meta])*
        $name:ident, default $default:ident $direction:ident,
        $($(#[$variant_meta:meta])* $variant:ident => $text:literal),+ $(,)?
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($(#[$variant_meta])* $variant),+
        }

        impl Key for $name {
            const ALL: &'static [Self] = &[$(Self::$variant),+];

            const DEFAULT: Sort<Self> = Sort {
                key: Self::$default,
                direction: Direction::$direction,
            };

            fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }
    };
}

keys! {
    /// The keys `list_executions` sorts by, oldest first by default.
    ExecutionKey, default Created Ascending,
    /// When the execution was created.
    Created => "created",
    /// The `EXECUTION_STATUS` value, by its name.
    Status => "status",
}

keys! {
    /// The keys `list_deployments` sorts by, by deployment id by default.
    DeploymentKey, default Deployment Ascending,
    /// The deployment id.
    Deployment => "deployment",
    /// The complete identifier of the artefact the deployment binds.
    Definition => "definition",
    /// When the latest version was deployed.
    Time => "time",
}

keys! {
    /// The keys `read_rates` sorts by, by complete identifier by default.
    RateKey, default Definition Ascending,
    /// The complete identifier of the decision module.
    Definition => "definition",
    /// The cards the module issued.
    Cards => "cards",
    /// The cards that drew an `accepted` feedback item.
    Accepted => "accepted",
    /// The cards that drew an `overridden` feedback item.
    Overridden => "overridden",
}

keys! {
    /// The keys `list_operator_actions` sorts by, newest first by default.
    ActionKey, default Sequence Descending,
    /// The journal sequence number.
    Sequence => "sequence",
    /// The role that signed the entry.
    SigningRole => "signing_role",
}

keys! {
    /// The keys `list_definitions` sorts by, in upload order by default.
    DefinitionKey, default Uploaded Ascending,
    /// When the artefact was loaded.
    Uploaded => "uploaded",
    /// The identifier the artefact declares.
    Definition => "definition",
    /// The artefact's kind, a work plan or task definition or a decision
    /// module.
    Kind => "kind",
}

#[cfg(test)]
mod tests {
    use super::{ActionKey, DefinitionKey, Direction, ExecutionKey, Key, Sort, SortError};

    #[test]
    fn no_sort_is_the_lists_default() {
        assert_eq!(Ok(ActionKey::DEFAULT), Sort::<ActionKey>::read(None, None));
        assert_eq!(
            Ok(Sort {
                key: ActionKey::Sequence,
                direction: Direction::Ascending
            }),
            Sort::<ActionKey>::read(None, Some("asc"))
        );
    }

    #[test]
    fn a_key_with_no_order_sorts_ascending() {
        assert_eq!(
            Ok(Sort {
                key: ExecutionKey::Status,
                direction: Direction::Ascending
            }),
            Sort::<ExecutionKey>::read(Some("status"), None)
        );
    }

    #[test]
    fn an_unknown_key_or_order_is_refused() {
        assert_eq!(
            Err(SortError::Key),
            Sort::<ExecutionKey>::read(Some("subject"), None)
        );
        assert_eq!(
            Err(SortError::Order),
            Sort::<ExecutionKey>::read(Some("created"), Some("down"))
        );
        assert_eq!(
            Err(SortError::Order),
            Sort::<ExecutionKey>::read(None, Some("ASC"))
        );
    }

    #[test]
    fn the_artefact_list_sorts_in_upload_order_by_default_and_refuses_any_other_key() {
        assert_eq!(
            Ok(Sort {
                key: DefinitionKey::Uploaded,
                direction: Direction::Ascending
            }),
            Sort::<DefinitionKey>::read(None, None)
        );
        for key in DefinitionKey::ALL {
            assert_eq!(Some(*key), DefinitionKey::named(key.as_str()));
        }
        assert_eq!(
            Err(SortError::Key),
            Sort::<DefinitionKey>::read(Some("approval_state"), None)
        );
    }

    #[test]
    fn a_sort_writes_the_pairs_it_reads_from() {
        let sort = Sort {
            key: ExecutionKey::Status,
            direction: Direction::Descending,
        };
        let [(_, key), (_, order)] = sort.pairs();
        assert_eq!(Ok(sort), Sort::read(Some(key), Some(order)));
    }
}
