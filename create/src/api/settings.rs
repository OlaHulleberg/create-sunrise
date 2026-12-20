//! Scroll-value settings widgets for addon blocks (`ScrollValueBehaviour`,
//! `ValueBoxTransform`, `ValueSettingsBoard`).
//!
//! Register a block with [`register_scroll_value`] from `Hooks::register` on both sides, after
//! declaring its block entity type. Its value is stored in the block entity's data under
//! [`DATA_KEY`] (`"ScrollValue"`), read and written with [`get_value`] and [`set_value`], and
//! edited through Create's value box, hover tip and one-row settings board. The value box is a
//! centred side box (`CenteredSideValueBoxTransform`) with a configurable south offset, scale and
//! side predicate; its activity, wrench requirement, formatting, change and short-click callbacks
//! and clipboard key are set on [`ScrollValueSpec`].

#[doc(inline)]
pub use crate::glue::interaction::addon_settings::{
    ActiveFn, ChangeFn, DATA_KEY, FormatFn, MAX_BOARD_COLUMNS, ScrollValueSpec, SettingsError,
    ShortFn, ShortInteract, SideFn, ValueBoxPlacement, ValueChange, ValueQuery, get_value,
    register_scroll_value, set_value, spec_of,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Direction;

    #[test]
    fn scroll_value_validation_clamping_and_stepping() {
        assert_eq!(
            register_scroll_value("bad", ScrollValueSpec::new("Price", 0, 10, 5, 1)),
            Err(SettingsError::InvalidId { id: "bad".into() })
        );
        assert_eq!(
            register_scroll_value(
                "create:brass_funnel",
                ScrollValueSpec::new("A", 1, 64, 1, 1)
            ),
            Err(SettingsError::ReservedNamespace {
                id: "create:brass_funnel".into()
            })
        );
        assert_eq!(
            register_scroll_value(
                "settings_test:bad_range",
                ScrollValueSpec::new("A", 10, 5, 5, 1)
            ),
            Err(SettingsError::InvalidRange)
        );
        assert_eq!(
            register_scroll_value(
                "settings_test:bad_step",
                ScrollValueSpec::new("A", 0, 10, 5, 0)
            ),
            Err(SettingsError::InvalidStep)
        );
        assert_eq!(
            register_scroll_value(
                "settings_test:bad_default",
                ScrollValueSpec::new("A", 0, 10, 20, 1)
            ),
            Err(SettingsError::InvalidDefault)
        );
        assert_eq!(
            register_scroll_value(
                "settings_test:bad_grid",
                ScrollValueSpec::new("A", 0, 10, 4, 5)
            ),
            Err(SettingsError::InvalidDefault)
        );
        assert_eq!(
            register_scroll_value(
                "settings_test:bad_milestone",
                ScrollValueSpec::new("A", 0, 10, 5, 1).with_milestone(0)
            ),
            Err(SettingsError::InvalidMilestone)
        );
        assert_eq!(
            register_scroll_value(
                "settings_test:bad_placement",
                ScrollValueSpec::new("A", 0, 10, 5, 1)
                    .with_placement(ValueBoxPlacement::centred().with_scale(f32::NAN))
            ),
            Err(SettingsError::InvalidPlacement)
        );
        assert_eq!(
            register_scroll_value(
                "settings_test:bad_offset",
                ScrollValueSpec::new("A", 0, 10, 5, 1).with_placement(
                    ValueBoxPlacement::centred().with_south_offset([0.5, f64::INFINITY, 0.5])
                )
            ),
            Err(SettingsError::InvalidPlacement)
        );
        assert_eq!(
            register_scroll_value(
                "settings_test:too_large",
                ScrollValueSpec::new("A", 0, MAX_BOARD_COLUMNS + 1, 0, 1)
            ),
            Err(SettingsError::BoardTooLarge)
        );

        let spec = ScrollValueSpec::new("Price", 0, 100, 10, 5);
        assert_eq!(
            register_scroll_value("settings_test:vendor", spec.clone()),
            Ok(())
        );
        assert_eq!(spec.clamp(-10), 0);
        assert_eq!(spec.clamp(12), 10);
        assert_eq!(spec.clamp(250), 100);
        assert_eq!(spec.step_by(10, 3), 25);
        assert_eq!(spec.step_by(5, -10), 0);
        assert_eq!(spec.column_of(12), 2);
        assert_eq!(spec.value_at_column(2), 10);
        assert_eq!(spec.format_value(1000), "1,000");
        assert_eq!(spec_of("settings_test:vendor"), Some(spec));

        // Re-registering replaces the setting.
        let replacement = ScrollValueSpec::new("Cost", 1, 9, 5, 2)
            .with_milestone(2)
            .with_requires_wrench(true)
            .with_clipboard_key("CostKey");
        assert_eq!(
            register_scroll_value("settings_test:vendor", replacement.clone()),
            Ok(())
        );
        assert_eq!(spec_of("settings_test:vendor"), Some(replacement));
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
}
