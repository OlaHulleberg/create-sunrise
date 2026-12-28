//! Hats on whoever drives a train or keeps a stock ticker (`EntityHats`, `CreateHatArmorLayer`; the
//! rules are `create_engine::hats`'s). The server tells each player's client who in its level wears
//! which; the client draws them on whatever part Create's `train_hat_info` names for the mob, read
//! from the resources as Create reads it.

use super::clients::PerClient;
use super::names::Named as _;
use super::server::ServerLevel;
use super::subsystem::Subsystem;
use super::worn::onto_part;
use crate::platform::serde_json::{Value, from_reader};
use crate::platform::{
    BlockEntityDrawContext, ClientHost, EntityLayers, EntityRef, EntityRenderLayer,
    EntityRenderState, FrameModel, Identifier, LayerTarget, ModelPart, PackType, StockLayerDraw,
};
use create_engine::Block;
use create_engine::hats::{self, Hat, HatInfo};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

pub struct Hats;

/// Ticks between two looks at who wears one.
const EVERY: i64 = 5;

/// A kind of mob: how it wears a hat and its model as baked, grown and as a baby.
struct Kind {
    info: HatInfo,
    models: [Option<ModelPart>; 2],
}

/// A hat, and its wearer's kind once that was seen.
type Worn = (Hat, Option<Rc<Kind>>);

thread_local! {
    static TOLD: PerClient<Vec<(u32, Hat)>> = PerClient::default();
    /// Who wears one on this client.
    static WORN: RefCell<HashMap<u32, Worn>> = RefCell::new(HashMap::new());
    static KINDS: RefCell<HashMap<String, Rc<Kind>>> = RefCell::new(HashMap::new());
}

impl Subsystem for Hats {
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        if lv.game_time() % EVERY != 0 {
            return;
        }
        let mut worn = super::trains::riding::hats(&*lv.host, lv.dim);
        worn.extend(keepers(lv));
        worn.sort_unstable_by_key(|w| w.0);
        for player in lv.players() {
            let news = TOLD
                .with(|t| (!worn.is_empty() || t.get(player).is_some()) && t.tell(player, &worn));
            if news {
                let data = hats::encode(&worn);
                super::net::send_to_player(lv.host, player, hats::CHANNEL, &data);
            }
        }
    }

    fn server_message(&self, _host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != hats::CHANNEL {
            return false;
        }
        if let Some(worn) = hats::decode(data) {
            WORN.with_borrow_mut(|w| {
                *w = worn
                    .into_iter()
                    .map(|(id, hat)| (id, (hat, None)))
                    .collect();
            });
        }
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        WORN.with_borrow_mut(|worn| {
            if !worn.is_empty() {
                kind_of(&*host, PLAYER);
            }
            for (id, (_, kind)) in worn.iter_mut().filter(|(_, w)| w.1.is_none()) {
                *kind = host
                    .entity(*id)
                    .and_then(|e| e.kind(&*host))
                    .map(|k| kind_of(&*host, &k.name(&*host)));
            }
        });
    }

    fn models_baked(&self, _host: &mut dyn ClientHost) {
        KINDS.with_borrow_mut(HashMap::clear);
        WORN.with_borrow_mut(|w| w.values_mut().for_each(|w| w.1 = None));
    }

    fn client_reset(&self) {
        WORN.with_borrow_mut(HashMap::clear);
    }
}

/// `getLogisticsHatFor` for all who sit on a seat of the level.
fn keepers(lv: &ServerLevel<'_>) -> Vec<(u32, Hat)> {
    let ticker = |at: [i32; 3]| lv.create_block(at) == Some(Block::StockTicker);
    super::contraptions::seats::riders(lv)
        .into_iter()
        .filter(|e: &EntityRef| lv.host.living(*e).is_some())
        .filter_map(|e| {
            let at = e.position(&*lv.host)?.map(|v| v.floor() as i32);
            let beside = Hat::sides()
                .filter(|d| ticker(std::array::from_fn(|i| at[i] + d[i])))
                .count();
            Some((e.id(), Hat::beside(beside)?))
        })
        .collect()
}

/// `TrainHatInfoReloadListener`: how mobs of `kind` wear one.
fn kind_of(host: &dyn ClientHost, kind: &str) -> Rc<Kind> {
    if let Some(known) = KINDS.with_borrow(|k| k.get(kind).cloned()) {
        return known;
    }
    let (ns, name) = kind.split_once(':').unwrap_or(("minecraft", kind));
    let info = Identifier::parse(&format!("{ns}:train_hat_info/{name}.json"))
        .ok()
        .and_then(|id| host.open_resource(PackType::ClientResources, &id).ok()?)
        .and_then(|r| from_reader(r).ok())
        .map(|json: Value| read_info(&json))
        .unwrap_or_default();
    let models = ["", "_baby"].map(|age| host.bake_layer(&format!("{ns}:{name}{age}#main")));
    let read = Rc::new(Kind { info, models });
    KINDS.with_borrow_mut(|k| k.insert(kind.to_owned(), read.clone()));
    read
}

/// `TrainHatInfo.CODEC`.
fn read_info(json: &Value) -> HatInfo {
    let number = |v: &Value| v.as_f64().map(|v| v as f32);
    let offset = |i: usize| number(&json["offset"][i]).unwrap_or(0.0);
    HatInfo {
        part: json["model_part"].as_str().unwrap_or_default().to_owned(),
        cube: json["cube_index"].as_u64().unwrap_or(0) as usize,
        offset: std::array::from_fn(offset),
        scale: number(&json["scale"]).unwrap_or(1.0),
    }
}

/// The corners of the box `cube` of `part` (`lastChild.cubes.get(..)`), none for a part without.
fn cube_of(part: &ModelPart, cube: usize) -> Option<([f32; 3], [f32; 3])> {
    let cubes: Vec<_> = part.polygons.chunks(6).collect();
    let faces = cubes.get(cube.min(cubes.len().checked_sub(1)?))?;
    let corners = || faces.iter().flat_map(|f| f.vertices.iter().map(|v| v.pos));
    let by = |pick: fn(f32, f32) -> f32, from: f32| {
        corners().fold([from; 3], |at, v| {
            std::array::from_fn(|i| pick(at[i], v[i]))
        })
    };
    Some((by(f32::min, f32::INFINITY), by(f32::max, f32::NEG_INFINITY)))
}

/// A head's box, for a model not found by its kind.
const HEAD: ([f32; 3], [f32; 3]) = ([-4.0, -8.0, -4.0], [4.0, 0.0, 4.0]);

/// One layer for the players' models, of a kind known beforehand, and one for the mobs'.
struct HatLayer {
    player: bool,
}

/// Another player's kind can't be read on a client.
const PLAYER: &str = "minecraft:player";

impl EntityRenderLayer for HatLayer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        model: Option<&dyn FrameModel>,
        draw: &mut dyn BlockEntityDrawContext,
        _stock: &mut dyn StockLayerDraw,
    ) -> Result<(), String> {
        let worn = WORN.with_borrow(|w| w.get(&entity.id).cloned());
        let worn = worn.map(|(hat, kind)| match self.player {
            true => (hat, KINDS.with_borrow(|k| k.get(PLAYER).cloned())),
            false => (hat, kind),
        });
        let (Some((hat, Some(kind))), Some(model), Some(living)) = (worn, model, &entity.living)
        else {
            return Ok(());
        };
        if entity.head_equipment().is_some() {
            return Ok(());
        }
        let name = match hat {
            Hat::Train => "part_train_hat",
            Hat::Logistics => "part_logistics_hat",
        };
        let Some(block) = super::states::partial(name) else {
            return Ok(());
        };
        let child = |at: usize, name: &str| {
            let mut next = model.part_at(at)?.first_child;
            while let Some(part) = next.and_then(|i| model.part_at(i)) {
                if part.name == name {
                    return Some(part.index);
                }
                next = part.next_sibling;
            }
            None
        };
        let named = |name: &str| model.part(name).map(|p| p.index);
        let at = hats::part_of(&kind.info, model.root().index, child, named);
        let path = onto_part(draw, living.scale, model, at);
        let baked = kind.models[usize::from(living.is_baby)].as_ref();
        let baked = baked.and_then(|root| {
            path.iter().skip(1).try_fold(root, |part, name| {
                part.children().find(|(n, _)| n == name).map(|(_, p)| p)
            })
        });
        let cube = match baked {
            Some(part) => cube_of(part, kind.info.cube),
            None => Some(HEAD),
        };
        if let Some((min, max)) = cube {
            let (to, size) = hats::seat(&kind.info, min, max);
            draw.translate(to);
            draw.scale([size; 3]);
        }
        draw.scale([1.0, -1.0, -1.0]);
        draw.translate([0.0, -2.25 / 16.0, 0.0]);
        draw.rotate_about([1.0, 0.0, 0.0], -8.5, [0.0; 3]);
        super::states::draw_block(&mut *draw, block, &[("facing", "up")]);
        Ok(())
    }
}

/// `CreateHatArmorLayer.registerOnAll`.
pub(crate) fn layers(layers: &mut dyn EntityLayers) {
    let players = layers.player_models().iter();
    let players: Vec<_> = players.map(|m| LayerTarget::Player(*m)).collect();
    // The dragon's renderer takes no layers.
    let takes = |k: &&String| layers.is_living(k) && *k != "minecraft:ender_dragon";
    let mobs = layers.entity_types().iter().filter(takes);
    let mobs: Vec<_> = mobs.map(|k| LayerTarget::Entity(k.clone())).collect();
    for (player, targets) in [(true, players), (false, mobs)] {
        let layer: Arc<dyn EntityRenderLayer> = Arc::new(HatLayer { player });
        for target in targets {
            // The game logs a refusal itself.
            let _ = layers.add(target, layer.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::contraptions::seats;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::{Compound, ServerHost};

    /// `getLogisticsHatFor`: who sits beside one stock ticker wears a hat, beside two none.
    #[test]
    fn players_hear_who_sits_beside_a_ticker() {
        const TICKER: &str = "create:stock_ticker[facing=north]";
        const SEAT: [i32; 3] = [5, 64, 5];
        isolated_assembly(
            "glue::hats::tests::players_hear_who_sits_beside_a_ticker",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[(TICKER, 0)], |_| {});
                with_test_world(world, || {
                    s.join(1);
                    s.online.push(1);
                    s.standing.retain(|(uuid, _)| *uuid != 1);
                    s.standing.push((1, [5.5, 64.0, 5.5]));
                    let rider = (&s as &dyn ServerHost).player(1).unwrap().entity();
                    let stand = {
                        let lv = s.level();
                        let at = [5.5, 64.0, 5.5];
                        let made = (lv.level).summon(
                            &mut *lv.host,
                            seats::ENTITY_TYPE,
                            at,
                            Compound::new(),
                        );
                        made.unwrap().unwrap()
                    };
                    s.mounted = Some((rider, stand));
                    seats::seat_for_test(0, SEAT, stand, true);
                    let heard = |s: &mut TestServer| {
                        s.sent.clear();
                        Hats.level_tick(&mut s.level());
                        let told = s.sent.iter().filter(|m| m.1 == hats::CHANNEL);
                        told.map(|m| (m.0, hats::decode(&m.2).unwrap()))
                            .collect::<Vec<_>>()
                    };
                    let nothing = Vec::<(u128, Vec<(u32, Hat)>)>::new();
                    assert_eq!(heard(&mut s), nothing, "no ticker");
                    s.place([5, 65, 6], TICKER);
                    let worn = vec![(rider.id(), Hat::Logistics)];
                    assert_eq!(heard(&mut s), [(1, worn)]);
                    assert_eq!(heard(&mut s), nothing, "told once");
                    s.place([4, 64, 5], TICKER);
                    assert_eq!(heard(&mut s), [(1, Vec::new())], "beside two");
                });
            },
        );
    }

    #[test]
    fn a_hat_s_place_reads_as_create_writes_it() {
        let read = |s: &str| read_info(&crate::platform::serde_json::from_str(s).unwrap());
        assert_eq!(read("{}"), HatInfo::default());
        let told =
            read(r#"{"model_part":"body/head","cube_index":2,"offset":[1,-2.5,3],"scale":0.5}"#);
        assert_eq!(told.part, "body/head");
        assert_eq!(
            (told.cube, told.offset, told.scale),
            (2, [1.0, -2.5, 3.0], 0.5)
        );
    }
}
