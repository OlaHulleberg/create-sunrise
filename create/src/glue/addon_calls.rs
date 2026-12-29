//! Create's calls into other mods' callbacks (`create::api`'s registrations).
//!
//! Every one goes through [`Role::call`], which catches a panic there: it is logged once as an
//! error naming the mod and the callback, and that one registration is dropped. A dropped
//! registration is never called again, so Create goes on as if it had not been made. What tears
//! down a registration's traces (its kinetic part, link or edge point) still knows its block.

use crate::platform::content::crash::current_native_mod;
use crate::platform::{HostTransaction as _, ServerHost};
use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a mod registered a callback as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    ActiveArea,
    AirSource,
    ArmPoint,
    AssemblyStep,
    Attachment,
    Attribute,
    Unsupportive,
    BasinPredicate,
    BeltInput,
    BeltProcessing,
    BogeyRenderer,
    Condition,
    Conductor,
    ContraptionUse,
    DeployerSearch,
    DispenseBehaviour,
    DisplaySource,
    DisplayTarget,
    EdgePoint,
    FanType,
    Forwarder,
    FilterSlot,
    FluidFilter,
    FluidItem,
    GoggleTooltip,
    HoveringTooltip,
    Heater,
    Instruction,
    ItemRequirement,
    KineticPart,
    Link,
    MountedItems,
    Movement,
    MovementRenderer,
    MovingInteraction,
    Observable,
    OverlayIcon,
    OwnSpeed,
    PlacementHelper,
    RecipeConversion,
    ScheduleSummary,
    SchematicItem,
    ScrollValue,
    SpoutBasin,
    SpoutBlock,
    SpoutEntity,
    SpoutItem,
    SpoutFillable,
    TrainFuel,
    Unpacking,
    WearingPredicate,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::ActiveArea => "contraption active area",
            Self::AirSource => "air current source",
            Self::ArmPoint => "mechanical arm point",
            Self::AssemblyStep => "sequenced assembly step",
            Self::Attachment => "contraption attachment",
            Self::Attribute => "item attribute",
            Self::Unsupportive => "contraption unsupportive faces",
            Self::BasinPredicate => "basin recipe predicate",
            Self::BeltInput => "belt input",
            Self::BeltProcessing => "belt processing",
            Self::BogeyRenderer => "bogey renderer",
            Self::Condition => "schedule condition",
            Self::Instruction => "schedule instruction",
            Self::Conductor => "train conductor",
            Self::ContraptionUse => "contraption item use",
            Self::DeployerSearch => "deployer recipe search",
            Self::DispenseBehaviour => "mounted dispense behaviour",
            Self::DisplaySource => "display source",
            Self::DisplayTarget => "display target",
            Self::EdgePoint => "railway edge point",
            Self::FanType => "fan processing type",
            Self::Forwarder => "kinetic forwarder",
            Self::FilterSlot => "filter slot",
            Self::FluidFilter => "mounted fluid filter",
            Self::FluidItem => "fluid item",
            Self::GoggleTooltip => "goggle tooltip",
            Self::HoveringTooltip => "hovering tooltip",
            Self::Heater => "boiler heater",
            Self::ItemRequirement => "schematic item requirement",
            Self::KineticPart => "kinetic part",
            Self::Link => "Redstone Link",
            Self::MountedItems => "mounted item storage",
            Self::MovementRenderer => "movement renderer",
            Self::Movement => "contraption movement behaviour",
            Self::MovingInteraction => "contraption interaction",
            Self::Observable => "threshold switch observable",
            Self::OverlayIcon => "overlay icon",
            Self::OwnSpeed => "pump turning by itself",
            Self::PlacementHelper => "placement helper",
            Self::RecipeConversion => "recipe conversion",
            Self::ScheduleSummary => "schedule summary",
            Self::SchematicItem => "schematic item",
            Self::ScrollValue => "scroll value setting",
            Self::SpoutBasin => "basin spouting behaviour",
            Self::SpoutBlock => "spouting block",
            Self::SpoutEntity => "spouting block entity",
            Self::SpoutItem => "spout item filling",
            Self::SpoutFillable => "spout fillable item",
            Self::TrainFuel => "train fuel",
            Self::Unpacking => "package unpacking",
            Self::WearingPredicate => "goggles wearing predicate",
        }
    }
}

/// A registration's id, with what it is registered for where one id serves several (a display
/// source's block).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Id<'a> {
    id: &'a str,
    on: &'a str,
}

impl<'a> Id<'a> {
    pub(crate) fn on(id: &'a str, on: &'a str) -> Self {
        Self { id, on }
    }
}

impl<'a> From<&'a str> for Id<'a> {
    fn from(id: &'a str) -> Self {
        Self { id, on: "" }
    }
}

struct Registration {
    role: Role,
    id: String,
    on: String,
    /// The `[mod] id` of the mod that registered it.
    owner: Option<&'static str>,
}

impl Registration {
    fn is(&self, role: Role, id: Id<'_>) -> bool {
        self.role == role && self.id == id.id && self.on == id.on
    }
}

static REGISTERED: RwLock<Vec<Registration>> = RwLock::new(Vec::new());
static DROPPED: RwLock<Vec<Registration>> = RwLock::new(Vec::new());
/// Whether anything was dropped: until then a call costs one load more than calling the callback.
static ANY_DROPPED: AtomicBool = AtomicBool::new(false);

impl Role {
    /// Notes that the mod now registering has registered `id`: a new registration, whatever
    /// became of an earlier one.
    pub(crate) fn registered<'a>(self, id: impl Into<Id<'a>>) {
        let id = id.into();
        let entry = Registration {
            role: self,
            id: id.id.to_owned(),
            on: id.on.to_owned(),
            owner: current_native_mod(),
        };
        let mut list = REGISTERED.write().unwrap_or_else(|e| e.into_inner());
        list.retain(|known| !known.is(self, id));
        list.push(entry);
        DROPPED
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|gone| !gone.is(self, id));
    }

    /// Whether `id` was dropped for a panic.
    pub(crate) fn dropped<'a>(self, id: impl Into<Id<'a>>) -> bool {
        ANY_DROPPED.load(Ordering::Acquire) && {
            let id = id.into();
            DROPPED
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|gone| gone.is(self, id))
        }
    }

    /// What `callback`, `id`'s callback named `name`, answers. None when it panicked, now or
    /// before: the caller then does what it does without a registration.
    ///
    /// Only the call itself belongs in `callback`, so that a panic unwinds none of Create's own
    /// frames: a world held around the call is given back as after any other answer.
    pub(crate) fn call<'a, R>(
        self,
        id: impl Into<Id<'a>>,
        name: &str,
        callback: impl FnOnce() -> R,
    ) -> Option<R> {
        let id = id.into();
        if self.dropped(id) {
            return None;
        }
        match catch_unwind(AssertUnwindSafe(callback)) {
            Ok(answer) => Some(answer),
            Err(panic) => {
                self.drop_registration(id, name, panic);
                None
            }
        }
    }

    /// [`Role::call`] for a callback that takes or gives goods Create holds: what it wrote before
    /// it panicked is undone, so that nothing is there twice. The caller goes by None as if the
    /// callback had not run.
    pub(crate) fn commit<'a, R>(
        self,
        host: &mut dyn ServerHost,
        id: impl Into<Id<'a>>,
        name: &str,
        callback: impl FnOnce(&mut dyn ServerHost) -> R,
    ) -> Option<R> {
        let id = id.into();
        let mut callback = Some(callback);
        let answer = host.transaction(|host, _| {
            let callback = callback.take().ok_or(())?;
            self.call(id, name, || callback(host)).ok_or(())
        });
        match (answer, callback) {
            (Ok(answer), _) => Some(answer),
            // No transaction can be opened here, so it has not run yet.
            (Err(_), Some(callback)) => self.call(id, name, || callback(host)),
            (Err(_), None) => None,
        }
    }

    #[cold]
    fn drop_registration(self, id: Id<'_>, name: &str, panic: Box<dyn Any + Send>) {
        let owner = REGISTERED
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|known| known.is(self, id))
            .and_then(|known| known.owner);
        {
            let mut dropped = DROPPED.write().unwrap_or_else(|e| e.into_inner());
            if dropped.iter().any(|gone| gone.is(self, id)) {
                std::mem::forget(panic);
                return;
            }
            dropped.push(Registration {
                role: self,
                id: id.id.to_owned(),
                on: id.on.to_owned(),
                owner,
            });
            ANY_DROPPED.store(true, Ordering::Release);
        }
        log::error!("{}", report(self, id, owner, name, &*panic));
        // Dropping what it panicked with runs the mod's code once more.
        std::mem::forget(panic);
    }
}

fn report(
    role: Role,
    id: Id<'_>,
    owner: Option<&str>,
    name: &str,
    panic: &(dyn Any + Send),
) -> String {
    let why = panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message");
    let owner = owner.map_or_else(|| "a mod".to_owned(), |owner| format!("the mod `{owner}`"));
    let on = if id.on.is_empty() {
        String::new()
    } else {
        format!(" of `{}`", id.on)
    };
    format!(
        "create: {owner} panicked in `{name}` of its {} `{}`{on}: {why}. That registration is \
         dropped until the game restarts; Create goes on without it. Report this to that mod's \
         authors, not to Create's",
        role.name(),
        id.id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::{try_with_world_mut, with_test_world, with_world};
    use std::path::Path;

    #[test]
    fn a_panic_drops_that_registration_and_no_other() {
        let mut asked = 0;
        let mut ask = |role: Role, id: &str, panics: bool| {
            role.call(id, "heat", || {
                asked += 1;
                assert!(!panics, "no heat");
                1.5
            })
        };
        Role::Heater.registered("calls:a");
        assert_eq!(ask(Role::Heater, "calls:a", false), Some(1.5));
        assert_eq!(ask(Role::Heater, "calls:a", true), None);
        assert!(Role::Heater.dropped("calls:a"));
        assert_eq!(ask(Role::Heater, "calls:a", false), None);
        assert_eq!(ask(Role::Heater, "calls:b", false), Some(1.5));
        assert_eq!(ask(Role::Link, "calls:a", false), Some(1.5));
        // Registered again, it is a new registration.
        Role::Heater.registered("calls:a");
        assert!(!Role::Heater.dropped("calls:a"));
        assert_eq!(ask(Role::Heater, "calls:a", false), Some(1.5));
        assert_eq!(asked, 5, "a dropped registration is not called");
    }

    #[test]
    fn one_id_on_several_blocks_is_dropped_on_the_one_that_panicked() {
        let [here, there] = ["calls:here", "calls:there"].map(|on| Id::on("calls:source", on));
        let boom = Role::DisplaySource.call(here, "provide_text", || panic!("boom"));
        assert_eq!(boom, None::<()>);
        assert!(Role::DisplaySource.dropped(here));
        assert!(!Role::DisplaySource.dropped(there));
    }

    #[test]
    fn the_report_names_the_mod_the_callback_and_the_registration() {
        let text = report(
            Role::SpoutBlock,
            "mymod:mould".into(),
            Some("mymod"),
            "fill",
            &"boom",
        );
        assert!(
            text.starts_with(
                "create: the mod `mymod` panicked in `fill` of its spouting block \
                 `mymod:mould`: boom."
            ),
            "{text}"
        );
        let text = report(
            Role::DisplaySource,
            Id::on("mymod:energy", "mymod:meter"),
            None,
            "provide_text",
            &String::from("boom"),
        );
        assert!(
            text.contains("its display source `mymod:energy` of `mymod:meter`: boom."),
            "{text}"
        );
    }

    #[test]
    fn a_panic_while_the_world_is_held_gives_it_back() {
        isolated_assembly(
            "glue::addon_calls::tests::a_panic_while_the_world_is_held_gives_it_back",
            || {
                let (_, world) = TestServer::with_extra_states(&[], &[], |_| {});
                with_test_world(world, || {
                    let answer = with_world(|_| {
                        Role::Condition.call("calls:wait", "condition", || panic!("boom"))
                    });
                    assert_eq!(answer, Some(None::<()>));
                    assert_eq!(try_with_world_mut(|_| ()), Some(()));
                });
            },
        );
    }

    /// Every call into another mod goes through [`Role::call`]: nothing else in the glue or the
    /// API catches a panic.
    #[test]
    fn only_this_module_catches_panics() {
        fn scan(dir: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let code = text.split("#[cfg(test)]\nmod ").next().unwrap();
                    if code.contains("catch_unwind") {
                        found.push(path.file_name().unwrap().to_string_lossy().into_owned());
                    }
                }
            }
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for dir in ["api", "glue"] {
            scan(&src.join(dir), &mut found);
        }
        assert_eq!(found, ["addon_calls.rs"]);
    }
}
