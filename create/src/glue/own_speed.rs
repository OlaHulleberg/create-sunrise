//! Pumps of other mods that turn by themselves (`create::api::blocks::AliasOptions::with_own_speed`):
//! in Java a `PumpBlockEntity` whose `attachKinetics` and `setSource` do nothing and which sets
//! its `speed`. The engine keeps the speed as a setting of the block and joins it to no network.

use super::addon_calls::Role;
use super::states;
use super::world::{level_index_for_key, level_of, try_with_world_mut, with_world};
use crate::api::blocks::OwnSpeedFn;
use crate::api::kinetics::{PartQuery, figure};
use crate::platform::{BlockState, Compound, Host, LevelHost, LevelRef, ServerHost};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

static SPEEDS: RwLock<Vec<(String, OwnSpeedFn)>> = RwLock::new(Vec::new());
/// Whether any block is registered: the block changes of a game without one cost nothing.
static ANY: AtomicBool = AtomicBool::new(false);

pub(crate) fn register(block: &str, speed: OwnSpeedFn) {
    let mut speeds = SPEEDS.write().unwrap_or_else(|e| e.into_inner());
    speeds.retain(|(b, _)| b != block);
    speeds.push((block.to_owned(), speed));
    Role::OwnSpeed.registered(block);
    ANY.store(true, Ordering::Relaxed);
}

fn speed_fn(block: &str) -> Option<OwnSpeedFn> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let speeds = SPEEDS.read().unwrap_or_else(|e| e.into_inner());
    speeds.iter().find(|(b, _)| b == block).map(|(_, f)| *f)
}

/// The speed of `state`, written as `text`, with its block entity's `data`: none once its
/// callback panicked, and `None` for any other block.
fn ask(state: BlockState, text: &str, data: &Compound) -> Option<f32> {
    let (block, properties) = states::split(text);
    let f = speed_fn(block)?;
    let query = PartQuery::new(state, &properties, data);
    let rpm = Role::OwnSpeed.call(block, "own_speed", || f(&query));
    Some(figure(rpm.unwrap_or(0.0)))
}

/// Whether the block `block` turns by itself (`ICogWheel.isSmallCog` is false of it, and
/// `IRotate.hideStressImpact` true).
pub(crate) fn is_registered_id(block: &str) -> bool {
    speed_fn(block).is_some()
}

/// Whether `state` is of a block that turns by itself.
pub(crate) fn is_registered(host: &dyn Host, state: BlockState) -> bool {
    ANY.load(Ordering::Relaxed)
        && host
            .block_state_string(state)
            .is_some_and(|text| speed_fn(states::split(&text).0).is_some())
}

/// After Create heard that the block at `pos` became `new`.
pub fn placed(level: &dyn LevelHost, dim: usize, pos: [i32; 3], new: BlockState) {
    if !ANY.load(Ordering::Relaxed) || level.state_block(new).and_then(speed_fn).is_none() {
        return;
    }
    let Some(text) = level.state_string(new) else {
        return;
    };
    let data = level
        .block_entity(pos)
        .and_then(|e| level.block_entity_data(e))
        .unwrap_or_default();
    if let Some(rpm) = ask(new, &text, &data) {
        with_world(|w| w.set_own_speed(dim, pos, rpm));
    }
}

/// The block entity at `pos` loads `data`: before its kinetic state is read.
pub(crate) fn loaded(
    host: &dyn Host,
    dim: usize,
    pos: [i32; 3],
    state: BlockState,
    data: &Compound,
) {
    if !is_registered(host, state) {
        return;
    }
    let text = host.block_state_string(state).unwrap_or_default();
    if let Some(rpm) = ask(state, &text, data) {
        with_world(|w| w.load_own_speed(dim, pos, rpm));
    }
}

/// `create::api::kinetics::refresh` of such a block; `None` for any other.
pub(crate) fn refresh(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
    if !ANY.load(Ordering::Relaxed) {
        return None;
    }
    let state = level.block_state(host, pos)?;
    let text = host.block_state_string(state)?;
    speed_fn(states::split(&text).0)?;
    let dim = level_of(level).or_else(|| level_index_for_key(level.dimension()));
    let data = host
        .block_entity(level, pos)
        .and_then(|e| e.data(host))
        .unwrap_or_default();
    let rpm = ask(state, &text, &data)?;
    Some(
        dim.and_then(|dim| {
            try_with_world_mut(|w| {
                w.set_own_speed(dim, pos, rpm);
                super::kinetics::republish(w, dim, pos);
            })
        })
        .is_some(),
    )
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use crate::api::blocks::{ActsAsError, AliasOptions, acts_as, acts_as_with};
    use crate::api::kinetics::{PartQuery, refresh};
    use crate::api::settings::{ScrollValueSpec, SettingsError, register_scroll_value, set_value};
    use crate::glue::deployer_clicks::{clear, place};
    use crate::glue::kinetics::{SAVED_KINETICS, saved_kinetics_to_nbt};
    use crate::glue::logistics::placement::beside_placed;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::{with_test_world, with_world};
    use crate::platform::prelude::*;
    use crate::platform::{
        BlockEntityTypeKey, Compound, Hooks, ModEntry, Registrar, RegistrationContext, Tag,
    };
    use create_engine::Block;
    use create_engine::kinetics::{Axis, Dir, Part};
    use std::sync::OnceLock;

    pub(in crate::glue) const PUMP: &str =
        "mymod:electric_pump[facing=east,powered=false,waterlogged=false]";
    const OFF: &str = "mymod:electric_pump[facing=east,powered=true,waterlogged=false]";
    const CREATE_S: &str = "create:mechanical_pump[facing=east,waterlogged=false]";
    const COG: &str = "create:cogwheel[axis=x,waterlogged=false]";
    const POS: [i32; 3] = [0, 64, 0];
    const BESIDE: [i32; 3] = [0, 65, 0];
    /// Set to this, the pump's mod answers no number.
    const BROKEN: i32 = 13;
    pub(in crate::glue) static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();

    /// The cogwheel and every state of Create's pump and the electric one, each numbered in its
    /// block.
    pub(in crate::glue) fn states() -> Vec<(&'static str, u16)> {
        let mut states = vec![(COG, 0)];
        let (mut own, mut create) = (0, 0);
        for facing in ["down", "up", "north", "south", "west", "east"] {
            for water in ["false", "true"] {
                let state = format!("create:mechanical_pump[facing={facing},waterlogged={water}]");
                states.push((&*state.leak(), create));
                create += 1;
                for powered in ["false", "true"] {
                    let state = format!(
                        "mymod:electric_pump[facing={facing},powered={powered},waterlogged={water}]"
                    );
                    states.push((&*state.leak(), own));
                    own += 1;
                }
            }
        }
        states
    }

    fn setting() -> ScrollValueSpec {
        ScrollValueSpec::new("Speed", 0, 256, 32, 1).with_on_change(|change| {
            let (level, pos) = (change.level(), change.pos());
            assert!(refresh(change.host(), level, pos));
        })
    }

    fn speed(q: &PartQuery<'_>) -> f32 {
        if q.property("powered") == Some("true") {
            return 0.0;
        }
        match setting().value_in(q.data) {
            BROKEN => f32::NAN,
            rpm => rpm as f32,
        }
    }

    pub(in crate::glue) fn register(r: &mut dyn Registrar) {
        crate::glue::kinetics::register_kinetics(r);
        register_settings(r);
    }

    fn register_settings(r: &mut dyn Registrar) {
        let kind = register_alias(r);
        register_scroll_value(r, "mymod:electric_pump", &kind, setting()).unwrap();
        let limit = ScrollValueSpec::new("Limit", 0, 100, 0, 1).with_data_key("Limit");
        register_scroll_value(r, "mymod:electric_pump", &kind, limit).unwrap();
    }

    fn register_pump(r: &mut dyn Registrar) -> BlockEntityTypeKey {
        crate::glue::kinetics::register_kinetics(r);
        register_alias(r)
    }

    fn register_alias(r: &mut dyn Registrar) -> BlockEntityTypeKey {
        let kind = (r.block_entity_type("mymod:electric_pump"))
            .blocks(&["mymod:electric_pump"])
            .build();
        let _ = KIND.set(kind);
        let options = AliasOptions::new().with_own_speed(speed);
        let pump = "create:mechanical_pump";
        acts_as_with(r, "mymod:electric_pump", &kind, pump, options).unwrap();
        kind
    }

    fn speeds() -> (Option<f32>, Option<f32>) {
        with_world(|w| {
            w.tick(0, &mut Vec::new());
            (w.speed(0, POS), w.speed(0, BESIDE))
        })
        .unwrap()
    }

    struct Pumps;

    #[crate::platform::__subscriptions]
    impl Hooks for Pumps {
        fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
            register_settings(r);
        }
    }

    /// The game tells the mod of a pump placed: it turns from then.
    #[test]
    fn a_pump_turns_once_the_game_tells_of_it() {
        isolated_assembly(
            "glue::own_speed::tests::a_pump_turns_once_the_game_tells_of_it",
            || {
                let addon = ModEntry::new("mymod", Box::new(Pumps));
                let states: &'static _ = states().leak();
                let (mut s, world) = TestServer::with_create_and_addon(states, &[], Some(addon));
                with_test_world(world, || {
                    let level = s.level_as(0, "minecraft:overworld").level;
                    crate::glue::world::note_level(level, 0);
                    s.entity_block(PUMP, *KIND.get().unwrap());
                    place(&mut s, POS, PUMP);
                    let [pump, air] = [PUMP, "minecraft:air"].map(|b| s.state(b));
                    with_world(|w| w.set_own_speed(0, POS, 0.0));
                    assert_eq!(speeds().0, Some(0.0));
                    let [x, y, z] = POS;
                    crate::platform::dispatch_block_changed(
                        &s.level_view(),
                        crate::platform::LevelDimension::Overworld,
                        crate::platform::BlockPos::new(x, y, z),
                        air,
                        pump,
                        crate::glue::server::update_all(),
                    );
                    assert_eq!(speeds().0, Some(32.0));
                });
            },
        );
    }

    /// An electric pump turns at what its data says, off while powered, and neither turns the
    /// cogwheel beside it nor is turned by it; Create's own pump in its place is turned.
    #[test]
    fn a_pump_turns_by_itself_and_joins_no_network() {
        isolated_assembly(
            "glue::own_speed::tests::a_pump_turns_by_itself_and_joins_no_network",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &states(), register);
                with_test_world(world, || {
                    let level = s.level_as(0, "minecraft:overworld").level;
                    crate::glue::world::note_level(level, 0);
                    s.keep_entities_of_same_block = true;
                    s.entity_block(PUMP, *KIND.get().unwrap());
                    place(&mut s, BESIDE, COG);
                    place(&mut s, POS, PUMP);
                    assert_eq!(speeds(), (Some(32.0), Some(0.0)), "its setting's default");
                    set_value(&mut s, level, POS, 128).unwrap();
                    assert_eq!(speeds(), (Some(128.0), Some(0.0)));

                    // Not asked again until told to.
                    let entity = s.block_entity(level, POS).unwrap();
                    let rpm = |n| Compound::from([("ScrollValue".into(), Tag::Int(n))]);
                    entity.replace_data(&mut s, rpm(64)).unwrap();
                    assert_eq!(speeds().0, Some(128.0));
                    assert!(refresh(&s, level, POS));
                    assert_eq!(speeds(), (Some(64.0), Some(0.0)));
                    // A structure put it back with its data.
                    for (set, turns) in [(BROKEN, 0.0), (64, 64.0)] {
                        entity.replace_data(&mut s, rpm(set)).unwrap();
                        crate::glue::addon_parts::data_replaced(&s, level, POS);
                        assert_eq!(speeds(), (Some(turns), Some(0.0)), "{set}");
                    }

                    // A state change asks by itself.
                    place(&mut s, POS, OFF);
                    assert_eq!(speeds(), (Some(0.0), Some(0.0)));
                    // The cogwheel turning beside it doesn't turn it.
                    let source = Part {
                        generated: 32.0,
                        capacity: 1024.0,
                        ..Part::half(Dir::East)
                    };
                    with_world(|w| w.set_addon_part(0, [-1, 65, 0], Some(source)));
                    assert_eq!(speeds(), (Some(0.0), Some(32.0)));
                    place(&mut s, POS, PUMP);
                    assert_eq!(speeds(), (Some(64.0), Some(32.0)));

                    // It loads at its speed: before anything asks it anew.
                    clear(&mut s, BESIDE);
                    with_world(|w| w.dims[0] = Default::default());
                    let entity = s.block_entity(level, POS).unwrap();
                    crate::glue::kinetics::entity_came(&mut s, entity);
                    assert_eq!(speeds(), (Some(64.0), None));
                    place(&mut s, BESIDE, COG);
                    with_world(|w| w.set_addon_part(0, [-1, 65, 0], Some(source)));
                    assert_eq!(speeds(), (Some(64.0), Some(32.0)));

                    // `ICogWheel.isSmallCog` is false of it, not of Create's.
                    let cogs = |s: &mut TestServer| {
                        let (cog, free) = with_world(|w| {
                            let free = w.valid_cog_position(0, BESIDE, true, Axis::X);
                            (w.cog_at(0, POS).is_some(), free)
                        })
                        .unwrap();
                        (cog, !free, beside_placed(&s.level_view(), POS).is_some())
                    };
                    assert_eq!(cogs(&mut s), (false, false, false));
                    // Create's pump put down in its place, as a player or a cannon does.
                    let create = s.state(CREATE_S);
                    let flags = crate::glue::server::update_all();
                    assert!(TestServer::level(&mut s).replace_state(POS, create, flags));
                    assert_eq!(speeds(), (Some(-32.0), Some(32.0)));
                    assert_eq!(cogs(&mut s), (true, true, true));
                    let joined = with_world(|w| w.dims[0].kinetics.saved_state(POS));
                    let joined = joined.flatten().unwrap();
                    assert_eq!(joined.source, Some(BESIDE));
                    place(&mut s, POS, PUMP);
                    assert_eq!(speeds(), (Some(32.0), Some(32.0)), "new, at its default");

                    let alone = with_world(|w| w.dims[0].kinetics.saved_state(POS));
                    let alone = alone.flatten().unwrap();
                    assert_eq!((alone.speed, alone.source), (32.0, None));

                    // Saved while it was a pump of Create's network, which it leaves as it loads,
                    // or at a speed it no longer turns at.
                    for (saved, set) in [(joined, 64), (alone, 100), (alone, 0)] {
                        clear(&mut s, BESIDE);
                        with_world(|w| w.dims[0] = Default::default());
                        let mut data = rpm(set);
                        let saved = Tag::Compound(saved_kinetics_to_nbt(saved));
                        data.insert(SAVED_KINETICS.into(), saved);
                        s.set_entity_data(POS, data);
                        let entity = s.block_entity(level, POS).unwrap();
                        crate::glue::kinetics::entity_came(&mut s, entity);
                        // At once: no tick is spent at another speed.
                        let now = with_world(|w| w.speed(0, POS)).flatten();
                        assert_eq!(now, Some(set as f32));
                        let state = with_world(|w| w.dims[0].kinetics.saved_state(POS));
                        let network = state.flatten().unwrap().network.map(|n| n.id);
                        assert_ne!(network, joined.network.map(|n| n.id), "not the cogwheel's");
                        place(&mut s, BESIDE, COG);
                        with_world(|w| w.set_addon_part(0, [-1, 65, 0], Some(source)));
                        assert_eq!(speeds(), (Some(set as f32), Some(32.0)));
                        let saved = with_world(|w| w.dims[0].kinetics.saved_state(POS));
                        assert_eq!(saved.flatten().map(|s| s.source), Some(None));
                    }
                });
            },
        );
    }

    /// Turned to another axis (`KineticBlock.updateIndirectNeighbourShapes` stops it) by a write
    /// or by the wrench's wheel, it turns on at the speed it had, and a refresh tells its clients.
    #[test]
    fn a_pump_turned_to_another_axis_turns_on() {
        isolated_assembly(
            "glue::own_speed::tests::a_pump_turned_to_another_axis_turns_on",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &states(), register);
                with_test_world(world, || {
                    let level = s.level_as(0, "minecraft:overworld").level;
                    crate::glue::world::note_level(level, 0);
                    s.keep_entities_of_same_block = true;
                    s.entity_block(PUMP, *KIND.get().unwrap());
                    place(&mut s, POS, PUMP);
                    assert_eq!(speeds().0, Some(32.0));
                    place(&mut s, POS, &PUMP.replace("east", "up"));
                    assert_eq!(speeds().0, Some(32.0), "written");
                    let next = s.state(PUMP);
                    let mut lv = TestServer::level(&mut s);
                    assert!(crate::glue::items::wrench::switch_state(&mut lv, POS, next));
                    assert_eq!(speeds().0, Some(32.0), "by the wheel");

                    // Its mod wrote its own data alone: a refresh writes Create's again.
                    let entity = s.block_entity(level, POS).unwrap();
                    s.saves_apart = true;
                    crate::glue::kinetics::publish_saved(&mut TestServer::level(&mut s));
                    entity.replace_data(&mut s, Compound::new()).unwrap();
                    assert!(refresh(&s, level, POS));
                    crate::glue::kinetics::publish_saved(&mut TestServer::level(&mut s));
                    let data = &s.entity_data[&POS];
                    assert!(data.contains_key(&crate::glue::kinetics::SPEEDS.into()));
                });
            },
        );
    }

    /// Only a pump turns by itself, and only one that does has a setting, registered before or
    /// after.
    #[test]
    fn only_a_pump_that_turns_by_itself_has_a_setting() {
        isolated_assembly(
            "glue::own_speed::tests::only_a_pump_that_turns_by_itself_has_a_setting",
            || {
                let (_s, _world) = TestServer::with_extra_states(&[], &[], |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    let mut kind = |id: &str| r.block_entity_type(id).blocks(&[id]).build();
                    let [first, own, plain] =
                        ["mymod:first", "mymod:own", "mymod:plain"].map(&mut kind);
                    let pump = "create:mechanical_pump";
                    let options = || AliasOptions::new().with_own_speed(speed);
                    assert_eq!(
                        acts_as_with(r, "mymod:axle", &plain, "create:shaft", options()),
                        Err(ActsAsError::UnsupportedOwnSpeed {
                            create_block: "create:shaft".into()
                        })
                    );
                    register_scroll_value(r, "mymod:first", &first, setting()).unwrap();
                    let refused = Err(ActsAsError::AlreadyRegistered {
                        block: "mymod:first".into(),
                    });
                    assert_eq!(acts_as(r, "mymod:first", &first, pump), refused);
                    acts_as_with(r, "mymod:first", &first, pump, options()).unwrap();

                    acts_as_with(r, "mymod:own", &own, pump, options()).unwrap();
                    register_scroll_value(r, "mymod:own", &own, setting()).unwrap();

                    acts_as(r, "mymod:plain", &plain, pump).unwrap();
                    assert_eq!(
                        register_scroll_value(r, "mymod:plain", &plain, setting()),
                        Err(SettingsError::ActsAsCreate {
                            id: "mymod:plain".into()
                        })
                    );
                });
            },
        );
    }

    /// Create saves a pump's own fields over what the block entity has under their keys, and sends
    /// its clients others: a setting is kept under none of them, whichever is registered first.
    #[test]
    fn its_settings_are_kept_under_no_key_of_create_s_pump() {
        isolated_assembly(
            "glue::own_speed::tests::its_settings_are_kept_under_no_key_of_create_s_pump",
            || {
                let (_s, _world) = TestServer::with_extra_states(&[], &[], |r| {
                    let kind = register_pump(r);
                    let id = "mymod:electric_pump";
                    let keyed = |key: &str| setting().with_data_key(key);
                    for key in ["Owner", "Connections", "ScrollOption", "Flow"] {
                        assert_eq!(
                            register_scroll_value(r, id, &kind, keyed(key)),
                            Err(SettingsError::InvalidDataKey { key: key.into() })
                        );
                    }
                    register_scroll_value(r, id, &kind, keyed("Limit")).unwrap();
                    let mut kind = |id: &str| r.block_entity_type(id).blocks(&[id]).build();
                    let [first, plain] = ["mymod:first", "mymod:plain"].map(&mut kind);
                    let pump = "create:mechanical_pump";
                    let options = AliasOptions::new().with_own_speed(speed);
                    register_scroll_value(r, "mymod:first", &first, keyed("Owner")).unwrap();
                    assert_eq!(
                        acts_as_with(r, "mymod:first", &first, pump, options),
                        Err(ActsAsError::AlreadyRegistered {
                            block: "mymod:first".into()
                        })
                    );
                    register_scroll_value(r, "mymod:plain", &plain, keyed("Owner")).unwrap();
                    let refused =
                        register_scroll_value(r, "mymod:plain", &plain, keyed("create:x"));
                    assert!(matches!(refused, Err(SettingsError::InvalidDataKey { .. })));
                });
            },
        );
    }

    /// `IRotate.hideStressImpact`: goggles tell the stress of Create's pump and none of it.
    #[test]
    fn goggles_tell_no_stress_of_it() {
        use crate::glue::interaction::{TestClient, block_target, tells};
        use crate::platform::{Identifier, ItemStack};
        isolated_assembly(
            "glue::own_speed::tests::goggles_tell_no_stress_of_it",
            || {
                let items = ["create:goggles"];
                let told = [PUMP, CREATE_S].map(|pump| {
                    let (mut s, _) =
                        TestServer::with_extra_states_and_items(&states(), &items, |r| {
                            // No setting: its box would hide what goggles tell.
                            register_pump(r);
                            let _ = crate::api::goggles::add_wearing_item("create:goggles");
                        });
                    s.join(1);
                    let data = Compound::from([(
                        crate::glue::kinetics::THEORY.into(),
                        Tag::Float(32.0f32.to_bits()),
                    )]);
                    s.with_entity(POS, pump, *KIND.get().unwrap(), data);
                    let goggles = Identifier::parse("create:goggles").unwrap();
                    let client = TestClient {
                        player: crate::glue::player_of(&s, 1).unwrap(),
                        head: Some(ItemStack::of(s.item_key(&goggles).unwrap())),
                        main_hand: None,
                        target: Some(block_target(POS, s.state(pump))),
                        server: s,
                    };
                    tells(&client)
                });
                assert_eq!(told, [false, true]);
            },
        );
    }

    /// `IRotate.hideStressImpact`, and the cogwheels' sound: neither is its.
    #[test]
    fn it_tells_no_stress_and_clicks_as_no_cogwheel() {
        use crate::glue::sources::ambience::clicks_as;
        use crate::platform::Identifier;
        isolated_assembly(
            "glue::own_speed::tests::it_tells_no_stress_and_clicks_as_no_cogwheel",
            || {
                let items = ["mymod:electric_pump", "create:mechanical_pump"];
                let (mut s, _) =
                    TestServer::with_extra_states_and_items(&states(), &items, register);
                s.join(1);
                let player = crate::glue::player_of(&s, 1).unwrap();
                let clicks = [PUMP, CREATE_S].map(|state| {
                    let state = s.state(state);
                    clicks_as(&s, state, Block::MechanicalPump)
                });
                assert_eq!(clicks, [false, true]);
                let items = [PUMP, CREATE_S].map(|state| {
                    let block = s.state(state).block();
                    let id = Identifier::parse(state.split('[').next().unwrap()).unwrap();
                    let item = s.item_key(&id).unwrap();
                    s.block_items.push((block, item));
                    item
                });
                let client = crate::glue::interaction::TestClient {
                    server: s,
                    player,
                    head: None,
                    main_hand: None,
                    target: None,
                };
                let lines =
                    items.map(|item| crate::glue::items::tooltip::kinetic_stats(&client, item));
                assert_eq!(lines.map(|l| l.len()), [0, 2]);
            },
        );
    }
}
