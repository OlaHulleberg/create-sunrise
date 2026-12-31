//! Scroll-value settings widgets for addon blocks (`ScrollValueBehaviour`,
//! `ValueBoxTransform`, `ValueSettingsBoard`).
//!
//! Register a block with [`register_scroll_value`] from `Hooks::register` on both sides, after
//! declaring the block and its block entity type, which must list the block. Its value is stored
//! in the block entity's data under [`DATA_KEY`] (`"ScrollValue"`), read and written with
//! [`get_value`] and [`set_value`], and edited through Create's value box, hover tip and settings
//! board (one row, or the creative motor's speed board for a kinetic setting). The value box is a
//! centred side box (`CenteredSideValueBoxTransform`) with a configurable south offset, scale and
//! side predicate; its activity, wrench requirement, formatting, change and short-click callbacks
//! and clipboard key are set on [`ScrollValueSpec`].
//!
//! A kinetic part ([`register_part`](super::kinetics::register_part)) may have a setting:
//! [`ScrollValueSpec::kinetic`] is the creative motor's speed board
//! (`KineticScrollValueBehaviour`), and Create's update tag then tells clients the value.
//!
//! A setting may be a pick from a list instead ([`ScrollValueSpec::options`],
//! `ScrollOptionBehaviour`): a board of icons, as a mechanical bearing's movement mode.
//!
//! A block may have several settings, each under a data key of its own
//! ([`ScrollValueSpec::with_data_key`], [`get_value_of`], [`set_value_of`]), and may be a
//! [hinge](super::contraptions::hinge) as well.
//!
//! Clients see the value Create sends them (see [`ValueQuery`]); any other block entity data an
//! [`ActiveFn`] or [`SideFn`] reads on a client must be in the addon's own update tag
//! (`BlockEntityPart::block_entity_update_tag`). A clipboard copies the value itself as
//! `{Value: <value>, Row: 0}` under the spec's clipboard key, and a paste clamps and snaps it.

#[doc(inline)]
pub use crate::glue::interaction::addon_settings::{
    ActiveFn, ChangeFn, DATA_KEY, FormatFn, MAX_BOARD_COLUMNS, ScrollValueSpec, SettingOption,
    SettingsError, ShiftFn, ShortFn, ShortInteract, SideFn, TurnFn, ValueBoxPlacement, ValueChange,
    ValueQuery, get_value, get_value_of, register_scroll_value, set_value, set_value_of, spec_of,
    spec_of_key,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Direction;

    #[test]
    fn scroll_value_validation_clamping_and_stepping() {
        let invalid = |spec: ScrollValueSpec| spec.validate().unwrap_err();
        assert_eq!(
            invalid(ScrollValueSpec::new("A", 10, 5, 5, 1)),
            SettingsError::InvalidRange
        );
        assert_eq!(
            invalid(ScrollValueSpec::new("A", 0, 10, 5, 0)),
            SettingsError::InvalidStep
        );
        assert_eq!(
            invalid(ScrollValueSpec::new("A", 0, 10, 20, 1)),
            SettingsError::InvalidDefault
        );
        assert_eq!(
            invalid(ScrollValueSpec::new("A", 0, 10, 4, 5)),
            SettingsError::InvalidDefault
        );
        assert_eq!(
            invalid(ScrollValueSpec::new("A", 0, 10, 5, 1).with_milestone(0)),
            SettingsError::InvalidMilestone
        );
        assert_eq!(
            invalid(
                ScrollValueSpec::new("A", 0, 10, 5, 1)
                    .with_placement(ValueBoxPlacement::centred().with_scale(f32::NAN))
            ),
            SettingsError::InvalidPlacement
        );
        assert_eq!(
            invalid(ScrollValueSpec::new("A", 0, 10, 5, 1).with_placement(
                ValueBoxPlacement::centred().with_south_offset([0.5, f64::INFINITY, 0.5])
            )),
            SettingsError::InvalidPlacement
        );
        // Create's widest board, the creative motor's, has 256 columns.
        assert_eq!(MAX_BOARD_COLUMNS, 256);
        assert_eq!(
            ScrollValueSpec::new("A", 0, MAX_BOARD_COLUMNS, 0, 1).validate(),
            Ok(())
        );
        assert_eq!(
            invalid(ScrollValueSpec::new("A", 0, MAX_BOARD_COLUMNS + 1, 0, 1)),
            SettingsError::BoardTooLarge
        );
        assert_eq!(
            ScrollValueSpec::new("A", 0, 2 * MAX_BOARD_COLUMNS, 0, 2).validate(),
            Ok(())
        );

        let spec = ScrollValueSpec::new("Price", 0, 100, 10, 5);
        assert_eq!(spec.validate(), Ok(()));
        assert_eq!(spec.clamp(-10), 0);
        assert_eq!(spec.clamp(12), 10);
        assert_eq!(spec.clamp(250), 100);
        assert_eq!(spec.step_by(10, 3), 25);
        assert_eq!(spec.step_by(5, -10), 0);
        assert_eq!(spec.column_of(12), 2);
        assert_eq!(spec.value_at_column(2), 10);
        assert_eq!(spec.format_value(1000), "1,000");
    }

    #[test]
    fn options_are_one_value_each_with_an_icon_on_the_sheet() {
        let two = || {
            vec![
                SettingOption::new("Pull", 3, 1),
                SettingOption::new("Push", 15, 15),
            ]
        };
        let spec = ScrollValueSpec::options("Mode", "HatchMode", two());
        assert_eq!(spec.validate(), Ok(()));
        assert_eq!((spec.min, spec.max, spec.default, spec.step), (0, 1, 0, 1));
        assert_eq!(spec.clipboard_key, "HatchMode");
        assert_eq!(spec.format_value(1), "Push");
        // The formatter is the options' own in Java.
        assert_eq!(spec.clone().with_formatter(double).format_value(0), "Pull");
        assert_eq!(spec.option(7).map(|o| o.icon), Some([15, 15]));
        assert_eq!(ScrollValueSpec::new("A", 0, 1, 0, 1).option(0), None);

        let refused = |spec: ScrollValueSpec| spec.validate().unwrap_err();
        assert_eq!(
            refused(ScrollValueSpec::options("Mode", "HatchMode", Vec::new())),
            SettingsError::InvalidRange
        );
        let off = vec![SettingOption::new("Pull", 16, 0)];
        assert_eq!(
            refused(ScrollValueSpec::options("Mode", "HatchMode", off)),
            SettingsError::InvalidOptions
        );
        let mut wide = ScrollValueSpec::options("Mode", "HatchMode", two());
        wide.max = 2;
        assert_eq!(refused(wide), SettingsError::InvalidOptions);
        let mut skips = ScrollValueSpec::options("Mode", "HatchMode", two());
        skips.step = 2;
        assert_eq!(refused(skips), SettingsError::InvalidOptions);
        let mut late = ScrollValueSpec::options("Mode", "HatchMode", two());
        (late.min, late.default) = (1, 1);
        assert_eq!(refused(late), SettingsError::InvalidOptions);
        let mut speed = ScrollValueSpec::options("Mode", "HatchMode", two());
        speed.kinetic = true;
        assert_eq!(refused(speed), SettingsError::InvalidOptions);
        let mut renamed = spec.clone();
        assert_eq!(renamed, spec);
        renamed.options[0].name = "Drag".into();
        assert_ne!(renamed, spec);
    }

    fn double(v: i32) -> String {
        format!("{}!", v * 2)
    }

    #[test]
    fn builders_store_callbacks_and_placement() {
        fn active(_: &ValueQuery<'_>) -> bool {
            true
        }
        fn side(_: Direction, _: &ValueQuery<'_>) -> bool {
            true
        }
        fn changed(_: &mut ValueChange<'_>) {}
        fn short(_: &mut ShortInteract<'_>) {}

        let placement = ValueBoxPlacement::centred()
            .with_south_offset([0.25, 0.75, 0.9])
            .with_scale(0.4)
            .with_side_active(side);
        let spec = ScrollValueSpec::new("Price", 0, 100, 10, 5)
            .with_milestone(5)
            .with_requires_wrench(true)
            .with_placement(placement)
            .with_formatter(double)
            .with_active(active)
            .with_on_change(changed)
            .with_on_short_interact(short)
            .with_clipboard_key("Price");
        assert_eq!(spec.milestone, 5);
        assert!(spec.requires_wrench);
        assert_eq!(spec.placement, placement);
        assert_eq!(spec.format_value(21), "42!");
        assert_eq!(spec.columns(), 20);
    }

    /// What the game or Create keeps in the same block entity is no setting's.
    #[test]
    fn a_data_key_is_not_one_of_creates() {
        let keyed = |key: &str| ScrollValueSpec::new("A", 0, 10, 5, 1).with_data_key(key);
        for key in [DATA_KEY, "MaxAngle", "RotationMode"] {
            assert_eq!(keyed(key).validate(), Ok(()), "{key}");
        }
        for key in [
            "",
            "id",
            "x",
            "components",
            "Speeds",
            "Freezes",
            "KineticState",
            "create:part",
            "Contraption",
            "HingeContraption",
        ] {
            let refused = SettingsError::InvalidDataKey { key: key.into() };
            assert_eq!(keyed(key).validate(), Err(refused), "{key}");
        }
        let data = crate::platform::Compound::from([
            (DATA_KEY.into(), crate::platform::Tag::Int(1)),
            ("MaxAngle".into(), crate::platform::Tag::Int(2)),
        ]);
        assert_eq!(keyed(DATA_KEY).value_in(&data), 1);
        assert_eq!(keyed("MaxAngle").value_in(&data), 2);
        assert_eq!(keyed("MinAngle").value_in(&data), 5);
        for other in [
            keyed("MaxAngle").with_row("Angle"),
            keyed("MaxAngle").with_board_formatter(double),
            keyed("MinAngle"),
        ] {
            assert_ne!(other, keyed("MaxAngle"));
            assert_eq!(other.clone(), other);
        }
    }
}
