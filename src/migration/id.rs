//! `next_id` allocation and the 9999 guard (Req 13, 14, 18, 37; Design 1.d, 3.i, 4.f; A4, A14).
//!
//! Both `next_id` and [`allocate`] are pure functions of the [`Inventory`] `scan` read from
//! disk, so `init`, `create` and `finalize` compute one and the same index without touching
//! the database or the filesystem.

use crate::error::{Error, ErrorCode, Result};
use crate::migration::name::MigrationName;
use crate::migration::scan::Inventory;

/// The highest index a `{NNNN}_` file prefix can hold (Req 18).
pub const MAX_ID: u16 = 9999;

/// The index the next file written takes: the highest counted index plus one, or `0` when
/// neither `migrations/` nor `transition_migrations/` holds one (Req 14, A4).
///
/// Files still in `finalization_migrations/` are not counted (Req 12); once `finalize` moves
/// one into `migrations/` it counts like any other migration (Req 25).
pub fn next_id(inv: &Inventory) -> u16 {
    inv.max_index().map_or(0, |highest| highest + 1)
}

/// [`next_id`], or `E_ID_SPACE_EXHAUSTED` when it would exceed [`MAX_ID`]. Callers call this
/// before they write or move any file (Req 18, 37).
pub fn allocate(inv: &Inventory) -> Result<u16> {
    within_ceiling(next_id(inv))
}

/// The index of a transition migration on `base`: one greater than its `migrations/`
/// counterpart (Req 14, Design 3.d), with the same ceiling as [`allocate`].
pub fn transition_id_for(base: u16) -> Result<u16> {
    within_ceiling(MigrationName::next_transition_index(base))
}

/// An index as it appears in a file prefix: `format_id(7) == "0007"` (A4).
pub fn format_id(id: u16) -> String {
    format!("{id:04}")
}

fn within_ceiling(id: u16) -> Result<u16> {
    if id > MAX_ID {
        return Err(Error::new(
            ErrorCode::E_ID_SPACE_EXHAUSTED,
            format!(
                "index space is exhausted: id `{id}` is above the highest migration index `{}`",
                format_id(MAX_ID)
            ),
        ));
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FINALIZATION_FOLDER, MIGRATIONS_FOLDER, TRANSITION_FOLDER};

    fn inv(files: &[(&str, &str)]) -> Inventory {
        Inventory::for_tests(files)
    }

    fn assert_exhausted(error: Error) {
        assert_eq!(error.code, ErrorCode::E_ID_SPACE_EXHAUSTED);
        assert_eq!(error.code.as_i32(), 6);
    }

    #[test]
    fn empty_inventory_is_zero() {
        assert_eq!(next_id(&inv(&[])), 0);
        assert_eq!(format_id(0), "0000");
    }

    #[test]
    fn max_of_migrations_and_transitions_plus_one() {
        assert_eq!(
            next_id(&inv(&[
                (MIGRATIONS_FOLDER, "0000_init_migrator.sql"),
                (MIGRATIONS_FOLDER, "0001_a.sql"),
            ])),
            2
        );
        assert_eq!(
            next_id(&inv(&[
                (MIGRATIONS_FOLDER, "0000_init_migrator.sql"),
                (MIGRATIONS_FOLDER, "0001_a.sql"),
                (TRANSITION_FOLDER, "0002_transition_0001_a.sql"),
            ])),
            3
        );
        assert_eq!(
            next_id(&inv(&[
                (MIGRATIONS_FOLDER, "0000_init_migrator.sql"),
                (MIGRATIONS_FOLDER, "0009_a.sql"),
                (TRANSITION_FOLDER, "0010_transition_0009_a.sql"),
            ])),
            11
        );
    }

    #[test]
    fn finalization_files_do_not_advance_next_id() {
        let base = [
            (MIGRATIONS_FOLDER, "0000_init_migrator.sql"),
            (MIGRATIONS_FOLDER, "0001_a.sql"),
        ];
        let without = next_id(&inv(&base));

        let mut with_finalization = base.to_vec();
        with_finalization.push((FINALIZATION_FOLDER, "0042_finalize_0001_a.sql"));
        assert_eq!(next_id(&inv(&with_finalization)), without);

        let mut finalized_in_migrations = base.to_vec();
        finalized_in_migrations.push((MIGRATIONS_FOLDER, "0042_finalize_0001_a.sql"));
        assert_eq!(next_id(&inv(&finalized_in_migrations)), 43);
    }

    #[test]
    fn next_id_ignores_gaps() {
        assert_eq!(
            next_id(&inv(&[
                (MIGRATIONS_FOLDER, "0000_init_migrator.sql"),
                (MIGRATIONS_FOLDER, "0005_a.sql"),
            ])),
            6
        );
    }

    #[test]
    fn allocate_at_ceiling() {
        let error = allocate(&inv(&[(MIGRATIONS_FOLDER, "9999_last_one.sql")])).unwrap_err();
        assert_exhausted(error);
    }

    #[test]
    fn allocate_below_ceiling() {
        assert_eq!(
            allocate(&inv(&[(MIGRATIONS_FOLDER, "9998_a.sql")])).unwrap(),
            9999
        );
    }

    #[test]
    fn transition_id_for_exhausts_at_9999() {
        assert_eq!(transition_id_for(1).unwrap(), 2);
        assert_eq!(transition_id_for(9998).unwrap(), 9999);
        assert_exhausted(transition_id_for(9999).unwrap_err());
    }

    #[test]
    fn formats_are_zero_padded() {
        assert_eq!(format_id(7), "0007");
        assert_eq!(format_id(9999), "9999");
    }
}
