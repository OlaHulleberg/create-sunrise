//! The update tags of Create's block entities: what their clients' copies are to hold
//! (`getUpdateTag`), and what they were told and is gone (`create_engine::told`).

use super::kinetics::{absent, synced};
use super::server::ServerLevel;
use crate::platform::{
    BlockEntityOnLoadEvent, BlockEntityPart, BlockEntityRef, BlockEntitySideScope,
    BlockEntityTypeKey, BlockPart, Compound, Registrar, ServerHost,
};
use create_engine::told::Told;
use std::cell::RefCell;

thread_local! {
    /// What the clients were told of each block entity. The game names no level as it asks for an
    /// update tag, so two levels' blocks at one position share theirs: at worst one is told that a
    /// key it never had is gone.
    static TOLD: RefCell<Told> = RefCell::default();
    /// Where another block entity came since the level's last tick, of those clients were sent.
    static REPLACED: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

/// The part every block entity type of Create's has: one that comes is told of ([`loaded`]).
struct Came;

#[crate::platform::sunrise_part]
impl BlockPart for Came {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Came {
    fn block_entity_on_load(&self, event: &mut BlockEntityOnLoadEvent<'_>) {
        if let Some((entity, host)) = super::loaded_entity(&mut event.subject) {
            loaded(&*host, entity);
        }
        if let BlockEntitySideScope::Client(scope) = &mut event.subject
            && let Some(pos) = scope.with_view(|v| v.position())
        {
            super::forget_drawn(pos);
        }
    }
}

/// Has the block entities of type `kind` told of as they come.
pub(super) fn attach(r: &mut dyn Registrar, kind: &BlockEntityTypeKey) {
    if let Err(e) = r.block_entity_part(kind, Came) {
        crate::create_log!("[create] the part that tells clients anew was refused: {e:?}");
    }
}

/// What the clients of the block entity at `pos` are sent of `keys` in its data `nbt`: those it
/// holds, and `absent()` for one they were sent before and it holds no more. None for nothing.
pub(crate) fn update_tag(
    pos: [i32; 3],
    nbt: &Compound,
    keys: impl Iterator<Item = &'static str>,
) -> Option<Compound> {
    let values = keys.map(|k| (k, synced(nbt, k).cloned()));
    let tag: Compound = if super::world::is_open() {
        TOLD.with_borrow_mut(|t| t.update(pos, values))
            .into_iter()
            .map(|(k, v)| (k.into(), v.unwrap_or_else(absent)))
            .collect()
    } else {
        // A saved chunk sent past the view distance, on its own thread: its clients get it whole.
        values.filter_map(|(k, v)| Some((k.into(), v?))).collect()
    };
    (!tag.is_empty()).then_some(tag)
}

/// A block entity came (`block_entity_on_load`). Where clients were sent another, it is sent to
/// them: a like state put in its place (`/clone`) is no change to the game, which sends nothing.
pub(crate) fn loaded(host: &dyn ServerHost, entity: BlockEntityRef) {
    let (Some(level), Some(pos)) = (entity.level(host), entity.position(host)) else {
        return;
    };
    if !TOLD.with_borrow(|t| t.knows(pos)) {
        return;
    }
    if let Some(dim) = level
        .dimension()
        .id(host)
        .and_then(super::world::level_index)
    {
        REPLACED.with_borrow_mut(|r| r.push((dim, pos)));
    }
}

/// Sends the block entities that came where clients were sent another, with what the tick gave
/// them.
pub(crate) fn level_tick(lv: &mut ServerLevel<'_>) {
    let here: Vec<_> = REPLACED.with_borrow_mut(|r| {
        let of_level = r.extract_if(.., |(dim, _)| *dim == lv.dim);
        of_level.map(|(_, pos)| pos).collect()
    });
    for pos in here {
        if let Some(entity) = lv.host.block_entity(lv.level, pos) {
            let _ = entity.sync(&mut *lv.host);
        }
    }
}

/// Column `chunk` left a level: its clients let go of it, unless another level has it loaded.
pub(crate) fn column_unloaded(chunk: [i32; 2]) {
    if !super::column_loaded(chunk) {
        TOLD.with_borrow_mut(|t| t.column_unloaded(chunk));
    }
}

/// The world closed.
pub(super) fn forget() {
    TOLD.take();
    REPLACED.take();
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use super::*;
    use crate::glue::trains::test_server::{LevelView, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::__private::{block_entity_type_key, resolve_block_entity_types};
    use crate::platform::calls::BlockEntityOnLoadCall;
    use crate::platform::{
        BlockEntityAccess, BlockEntityItemError, BlockEntityLevelReadAccess,
        BlockEntityLevelReadScope, BlockEntityReadView, BlockEntityScope, BlockEntitySideScope,
        BlockEntityView, BlockState, DetachedBlockEntityData, ItemStack, JavaString, LevelHost,
        ResidentBlockEntity, Tag, dispatch_block_entity_load_additional,
        dispatch_block_entity_on_load, dispatch_block_entity_update_tag,
    };
    use create_engine::world::{CreateWorld, StateTable};

    const AT: [i32; 3] = [20, 64, -3];
    const COLUMN: [i32; 2] = [1, -1];

    fn empty() -> CreateWorld {
        let none = std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>();
        CreateWorld::new(StateTable::new(1, none))
    }

    fn sent(held: &[&str]) -> Compound {
        let nbt = held.iter().map(|k| ((*k).into(), Tag::Int(1))).collect();
        update_tag(AT, &nbt, ["Speeds", "Mixer"].into_iter()).unwrap_or_default()
    }

    fn idle() -> Compound {
        Compound::from([("Speeds".into(), Tag::Int(1))])
    }

    fn stopped() -> Compound {
        Compound::from([("Speeds".into(), Tag::Int(1)), ("Mixer".into(), absent())])
    }

    #[test]
    fn a_key_is_taken_back_until_its_column_leaves_every_level() {
        with_test_world(empty(), || {
            assert_eq!(sent(&["Speeds"]), idle());
            assert!(sent(&["Speeds", "Mixer"]).contains_key(&"Mixer".into()));
            assert_eq!(sent(&["Speeds"]), stopped());
            // The Nether has the same column loaded.
            crate::glue::COLUMNS.with_borrow_mut(|c| c.extend([(0, COLUMN), (1, COLUMN)]));
            for (dim, then) in [(0, stopped()), (1, idle())] {
                crate::glue::forget_column(dim, COLUMN);
                column_unloaded(COLUMN);
                assert_eq!(sent(&["Speeds"]), then);
            }
        });
    }

    #[test]
    fn data_that_says_a_key_is_gone_is_sent_only_after_a_value() {
        with_test_world(empty(), || {
            let gone = Compound::from([("Mixer".into(), absent())]);
            assert_eq!(update_tag(AT, &gone, ["Mixer"].into_iter()), None);
            sent(&["Mixer"]);
            assert_eq!(update_tag(AT, &gone, ["Mixer"].into_iter()), Some(gone));
        });
    }

    /// The block entity of `TestServer` at a place, as the game hands it to `block_entity_on_load`.
    struct Coming<'a>(&'a mut TestServer, BlockState, [i32; 3]);

    /// The game tells of the block entity of type `id` at `pos`.
    pub(in crate::glue) fn tell(server: &mut TestServer, pos: [i32; 3], id: BlockEntityTypeKey) {
        let state = server.blocks[&pos];
        let mut coming = Coming(server, state, pos);
        let subject = BlockEntitySideScope::Server(BlockEntityScope::new(&mut coming));
        dispatch_block_entity_on_load(BlockEntityOnLoadCall { id, subject });
    }

    /// The block entities put over ones clients were sent, since this was last asked.
    pub(in crate::glue) fn replaced() -> Vec<(usize, [i32; 3])> {
        REPLACED.take()
    }

    /// The game loads `data` into the block entity of type `id` at `pos`.
    pub(in crate::glue) fn load(
        server: &TestServer,
        pos: [i32; 3],
        id: BlockEntityTypeKey,
        data: &Compound,
    ) {
        let loading = Loading(server.level_view(), server.blocks[&pos], pos, data);
        dispatch_block_entity_load_additional(id, BlockEntityLevelReadScope::new(&loading), data);
    }

    struct Loading<'a>(LevelView<'a>, BlockState, [i32; 3], &'a Compound);

    impl BlockEntityLevelReadAccess for Loading<'_> {
        fn with_view(&self, f: &mut dyn FnMut(BlockEntityReadView<'_>)) {
            let at = self.0.block_entity(self.2).unwrap();
            let data = DetachedBlockEntityData::new("", self.3);
            f(BlockEntityReadView::new(at, self.1, &data));
        }

        fn host(&self) -> &dyn LevelHost {
            &self.0
        }
    }

    impl BlockEntityAccess for Coming<'_> {
        fn with_view(&mut self, f: &mut dyn FnMut(BlockEntityView<'_>)) {
            let at = self.0.level_view().block_entity(self.2).unwrap();
            f(BlockEntityView::new(at, self.1, &mut Bare));
        }

        fn host(&mut self) -> &mut dyn ServerHost {
            self.0
        }
    }

    /// The data of a block entity with none.
    struct Bare;

    impl ResidentBlockEntity for Bare {
        fn id(&self) -> &str {
            ""
        }
        fn data_slots(&self) -> &[i32] {
            &[]
        }
        fn set_data_slot(&mut self, _: u32, _: i32) -> bool {
            false
        }
        fn set_data_slots(&mut self, _: &[i32]) -> bool {
            false
        }
        fn nbt(&self) -> &Compound {
            static NONE: std::sync::LazyLock<Compound> = std::sync::LazyLock::new(Compound::new);
            &NONE
        }
        fn set_nbt(&mut self, _: JavaString, _: Option<Tag>) -> bool {
            false
        }
        fn item_slots(&self) -> usize {
            0
        }
        fn item_slot(&self, _: u32) -> Option<(&str, u32)> {
            None
        }
        fn copy_item_slot(&self, _: u32) -> Option<ItemStack> {
            None
        }
        fn set_item_slot(
            &mut self,
            _: u32,
            _: Option<ItemStack>,
        ) -> Result<bool, BlockEntityItemError> {
            Err(BlockEntityItemError::Unavailable)
        }
        fn set_client_update_fields(&mut self, _: Compound) {}
    }

    #[test]
    fn a_block_entity_put_over_one_clients_were_sent_is_sent_to_them() {
        isolated_assembly(
            "glue::told::tests::a_block_entity_put_over_one_clients_were_sent_is_sent_to_them",
            || {
                let (mut server, world) = TestServer::with_create(&[], &[]);
                let kinds = [
                    (crate::glue::kinetics::TYPE, "Speeds"),
                    ("create:creative_crate", "FilterShown"),
                    ("create:placard", "Item"),
                    ("create:item_hatch", "Filter"),
                    ("create:table_cloth", "TableCloth"),
                    ("create:toolbox", "OpenCount"),
                    ("create:copycat", "Material"),
                    ("create:schematicannon", "Aim"),
                ];
                resolve_block_entity_types(kinds.map(|(kind, _)| kind), |_| Some(())).unwrap();
                with_test_world(world, || {
                    server.place(AT, "minecraft:stone");
                    for (kind, key) in kinds {
                        forget();
                        let id = block_entity_type_key(kind).unwrap();
                        server.set_entity_kind(AT, id);
                        let mut came = || {
                            tell(&mut server, AT, id);
                            replaced()
                        };
                        assert_eq!(came(), [], "{kind}: none was sent");
                        let used = Compound::from([(key.into(), Tag::Int(1))]);
                        for (nbt, sent) in [(&Compound::new(), None), (&used, Some(&used))] {
                            forget();
                            let was = DetachedBlockEntityData::new(kind, nbt);
                            let mut tag = None;
                            dispatch_block_entity_update_tag(AT, was.view(), &mut tag);
                            assert_eq!(tag.as_ref(), sent, "{kind}");
                            assert_eq!(came(), [(0, AT)], "{kind}: one over it");
                        }
                    }
                });
            },
        );
    }
}
