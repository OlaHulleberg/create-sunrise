package dev.createfuzz;

import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.simibubi.create.content.kinetics.KineticNetwork;
import com.simibubi.create.content.kinetics.base.IRotate;
import com.simibubi.create.content.kinetics.base.KineticBlockEntity;
import com.simibubi.create.content.kinetics.gauge.GaugeBlock;
import com.simibubi.create.content.kinetics.transmission.SplitShaftBlockEntity;
import com.simibubi.create.content.kinetics.transmission.sequencer.SequencerInstructions;

import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/** Normalized semantic observations; saved NBT is diagnostic only. */
final class Observations {
    static JsonObject snapshot(ServerLevel level, BlockPos origin, JsonObject c, net.minecraft.server.level.ServerPlayer actor) {
        JsonObject blocks = new JsonObject();
        var networks = new java.util.TreeMap<Long, java.util.List<String>>();
        JsonObject sizes = new JsonObject();
        var unspecified = new com.google.gson.JsonArray();
        JsonObject stale = new JsonObject();
        List<JsonObject> all = new ArrayList<>();
        for (JsonElement b : c.getAsJsonArray("blocks")) all.add(b.getAsJsonObject());
        if (c.has("events"))
            for (JsonElement b : c.getAsJsonArray("events")) all.add(b.getAsJsonObject());
        int[] lo = {24, 24, 24}, hi = {-24, -24, -24};
        for (JsonObject b : all)
            for (int a = 0; a < 3; a++) {
                int v = b.getAsJsonArray("pos").get(a).getAsInt();
                lo[a] = Math.min(lo[a], v);
                hi[a] = Math.max(hi[a], v);
            }
        boolean transportVersion=c.has("version")&&c.get("version").getAsInt()>=3;
        int padding=FluidBounds.enabled(c)?2:1;
        for (int a = 0; a < 3; a++) {
            lo[a]-=padding;
            hi[a]+=padding;
        }
        if (!all.isEmpty()
                && (lo[0] < -24
                        || lo[2] < -24
                        || lo[1] < 0
                        || hi[0] > 24
                        || hi[2] > 24
                        || hi[1] > 24)) throw new IllegalArgumentException("region exceeds slot");
        Map<BlockPos,List<Integer>> cracks=new java.util.HashMap<>();
        for (int x = lo[0]; x <= hi[0]; x++)
            for (int y = lo[1]; y <= hi[1]; y++)
                for (int z = lo[2]; z <= hi[2]; z++) {
                    String key = x + "," + y + "," + z;
                    BlockPos pos = origin.offset(x, y, z);
                    BlockState state = level.getBlockState(pos);
                    JsonObject snap = new JsonObject();
                    snap.addProperty("state", BlockStateParser.serialize(state));
                    var fs = state.getFluidState();
                    if (!fs.isEmpty()) {
                        var fluid = new JsonObject();
                        String id = net.minecraft.core.registries.BuiltInRegistries.FLUID.getKey(fs.getType()).toString().replace(":flowing_", ":");
                        fluid.addProperty("fluid", id);
                        fluid.addProperty("source", fs.isSource());
                        fluid.addProperty("amount", fs.getAmount());
                        fluid.addProperty("falling", fs.hasProperty(net.minecraft.world.level.material.FlowingFluid.FALLING) && fs.getValue(net.minecraft.world.level.material.FlowingFluid.FALLING));
                        snap.add("world_fluid", fluid);
                    }
                    BlockEntity be = level.getBlockEntity(pos);
                    FluidMachineObservations.add(be,snap);
                    var fluidNetwork=FluidObservations.observe(level,pos);if(fluidNetwork!=null)snap.add("fluid_network",fluidNetwork);
                    if (be instanceof com.simibubi.create.content.fluids.tank.FluidTankBlockEntity tank) {
                        var cbe = tank.getControllerBE();
                        if (cbe != null) {
                            var t = new JsonObject();
                            var cp = tank.getController().subtract(origin);
                            t.add("controller", CreateFuzz.GSON.toJsonTree(new int[]{cp.getX(), cp.getY(), cp.getZ()}));
                            t.addProperty("width", cbe.getWidth());
                            t.addProperty("height", cbe.getHeight());
                            var inv = cbe.getTankInventory();
                            t.addProperty("capacity", inv.getCapacity());
                            t.addProperty("amount", inv.getFluidAmount());
                            if (!inv.getFluid().isEmpty()) t.addProperty("fluid", FluidIds.of(inv.getFluid()));
                            snap.add("fluid_tank", t);
                        }
                    }
                    if (be != null) {var transport=TransportObservations.observe(be);if(transport!=null) snap.add("transport",transport); }
                    if (be != null) {
                        var tunnel=TransportObservations.tunnel(be);if(tunnel!=null) snap.add("tunnel",tunnel);
                        var funnel=TransportObservations.funnel(be);if(funnel!=null) snap.add("funnel",funnel);
                        var chute=TransportObservations.chute(be);if(chute!=null) snap.add("chute",chute);
                        // Ejectors' plates and throws belong to the version 3 transport contract; version 1
                        // kinetic cases use ejectors as stress loads only.
                        var ejector=transportVersion?TransportObservations.ejector(be):null;if(ejector!=null) snap.add("ejector",ejector);
                        var processing=transportVersion?ProcessingObservations.observe(be):null;if(processing!=null) snap.add("processing",processing);
                        if (transportVersion && be instanceof com.simibubi.create.content.kinetics.base.BlockBreakingKineticBlockEntity breaker) {
                            snap.add("breaking", BreakingObservations.breaker(breaker));
                            BlockPos shown = BreakingObservations.cracksAt(breaker);
                            if (shown != null) cracks.computeIfAbsent(shown.subtract(origin), k -> new ArrayList<>()).add(BreakingObservations.progress(breaker));
                        }
                        if(transportVersion && be instanceof com.simibubi.create.content.kinetics.deployer.DeployerBlockEntity deployer)
                            snap.add("deployer",DeployerObservations.observe(deployer,origin));
                    }
                    if (be instanceof com.simibubi.create.content.kinetics.belt.BeltBlockEntity belt) {
                        JsonObject b = new JsonObject();
                        b.add("controller",Persistence.beltController(belt.getController(),belt.beltLength,origin));
                        b.addProperty("length",belt.beltLength);
                        b.addProperty("index",belt.index);
                        b.addProperty("casing",belt.casing.name().toLowerCase(java.util.Locale.ROOT));
                        b.addProperty("covered",belt.covered);
                        b.add("color",belt.color.map(dye->(com.google.gson.JsonElement)new com.google.gson.JsonPrimitive(dye.getSerializedName())).orElse(com.google.gson.JsonNull.INSTANCE));
                        snap.add("belt",b);
                    }
                    if (be instanceof com.simibubi.create.content.kinetics.chainConveyor.ChainConveyorBlockEntity conveyor) {
                        var links=new java.util.ArrayList<int[]>();
                        for(var q:conveyor.connections) links.add(new int[]{q.getX(),q.getY(),q.getZ()});
                        links.sort(java.util.Arrays::compare);
                        snap.add("conveyor_links",CreateFuzz.GSON.toJsonTree(links));
                    }
                    if (be instanceof KineticBlockEntity k) {
                        snap.add("saved", Persistence.saved(k, origin));
                        snap.add("kinetic", kinetic(k));
                        if (k.network != null) {
                            networks.computeIfAbsent(k.network, ignored -> new ArrayList<>())
                                    .add(key);
                            sizes.addProperty(key, networkSize(k));
                            int removed = staleMembers(k);
                            if (removed > 0) stale.addProperty(key, removed);
                            if (UNSPECIFIED_SEEDS.contains(k.network)) unspecified.add(key);
                        }
                    }
                    var bracket =
                            com.simibubi.create.foundation.blockEntity.behaviour
                                    .BlockEntityBehaviour.get(
                                    level,
                                    pos,
                                    com.simibubi.create.content.decoration.bracket
                                            .BracketedBlockEntityBehaviour.TYPE);
                    if (bracket != null && bracket.getBracket() != null)
                        snap.addProperty(
                                "bracket", BlockStateParser.serialize(bracket.getBracket()));
                    // For reading mismatches only; never compared.
                    if (be != null && !(be instanceof com.simibubi.create.content.kinetics.belt.BeltBlockEntity))
                        snap.addProperty(
                                "debug", be.saveWithoutMetadata(level.registryAccess()).toString());
                    if(be!=null) {var payload=Persistence.payload(be,origin);if(payload!=null) snap.add("payload",payload);}
                    if (c.has("pending_ticks") && !state.isAir() && level.getBlockTicks().hasScheduledTick(pos, state.getBlock())) snap.addProperty("tick_pending", true);
                    blocks.add(key, snap);
                }
        cracks.forEach((p, stages) -> {
            stages.sort(null);
            blocks.getAsJsonObject(p.getX() + "," + p.getY() + "," + p.getZ()).add("cracks", BreakingObservations.cracks(stages));
        });
        JsonObject out = new JsonObject();
        out.addProperty("side", "java");
        out.add("origin", CreateFuzz.GSON.toJsonTree(new int[]{origin.getX(), origin.getY(), origin.getZ()}));
        out.add("save_phase",c.get("_save_phase"));
        out.add("item_outcomes",ItemInputs.outcomes(actor));
        out.add("drops",CaseIsolation.drops(origin));
        out.add("blocks", blocks);
        var partitions = new ArrayList<java.util.List<String>>(networks.values());
        for (var group : partitions) java.util.Collections.sort(group);
        partitions.sort(java.util.Comparator.comparing(group -> group.get(0)));
        JsonObject normalized = new JsonObject();
        normalized.add("partitions", CreateFuzz.GSON.toJsonTree(partitions));
        normalized.add("sizes", sizes);
        normalized.add("unspecified", unspecified);
        normalized.add("stale", stale);
        out.add("networks", normalized);
        return out;
    }

    /**
     * The network a kinetic entity names, or null when a reload just re-created the entity and it
     * has not ticked yet. Read without getOrCreateNetworkFor: observing must never mutate it.
     */
    @SuppressWarnings("unchecked")
    static KineticNetwork storedNetwork(KineticBlockEntity k) {
        try {
            var f =
                    com.simibubi.create.content.kinetics.TorquePropagator.class.getDeclaredField(
                            "networks");
            f.setAccessible(true);
            var worlds =
                    (java.util.Map<
                                    net.minecraft.world.level.LevelAccessor,
                                    java.util.Map<
                                            Long,
                                            com.simibubi.create.content.kinetics.KineticNetwork>>)
                            f.get(null);
            var networks = worlds.get(k.getLevel());
            return networks == null ? null : networks.get(k.network);
        } catch (ReflectiveOperationException ex) {
            throw new RuntimeException(ex);
        }
    }

    static KineticNetwork namedNetwork(KineticBlockEntity k) {
        KineticNetwork network = storedNetwork(k);
        if (network == null)
            throw new IllegalStateException("kinetic entity names an absent network");
        return network;
    }

    /** Networks a reload re-seeded from a figure Create does not repeat, by network id. */
    static final java.util.Set<Long> UNSPECIFIED_SEEDS = new java.util.HashSet<>();

    /**
     * `KineticBlockEntity.initialize` seeds a loaded network with its first entity's saved
     * figures (`KineticNetwork.initFromTE`). A cached figure that differs from the network's
     * recalculated one is not repeated by Java, so the size and totals the reload seeds from it
     * are not specified either. An entity a reload earlier in this tick re-created keeps the
     * figures that reload judged.
     */
    static void markUnspecifiedSeed(KineticBlockEntity k) {
        KineticNetwork network = storedNetwork(k);
        if (network == null)
            return;
        float[] totals = networkTotals(k);
        boolean fresh = close(field(k, "capacity"), totals[1]) && close(field(k, "stress"), totals[0])
                && field(k, "networkSize") == network.getSize();
        if (!fresh) UNSPECIFIED_SEEDS.add(k.network);
    }

    private static boolean close(float a, float b) {
        return Math.abs(a - b) <= 1e-3 * Math.max(Math.max(Math.abs(a), Math.abs(b)), 1);
    }

    static int networkSize(KineticBlockEntity k) {
        return namedNetwork(k).getSize();
    }

    /**
     * The members KineticNetwork.calculateStress would prune, those no longer the level's block
     * entity at their position, counted without pruning them.
     */
    static int staleMembers(KineticBlockEntity k) {
        int stale = 0;
        for (KineticBlockEntity be : namedNetwork(k).members.keySet())
            if (be.getLevel().getBlockEntity(be.getBlockPos()) != be)
                stale++;
        return stale;
    }

    /**
     * KineticNetwork.calculateStress and calculateCapacity over the entries still in the level,
     * summed as they sum them, without their pruning.
     */
    static float[] networkTotals(KineticBlockEntity k) {
        KineticNetwork network = namedNetwork(k);
        float stress =
                TransportObservations.<Float>field(network, KineticNetwork.class, "unloadedStress");
        for (KineticBlockEntity be : network.members.keySet())
            if (be.getLevel().getBlockEntity(be.getBlockPos()) == be)
                stress += network.getActualStressOf(be);
        float capacity =
                TransportObservations.<Float>field(network, KineticNetwork.class, "unloadedCapacity");
        for (KineticBlockEntity be : network.sources.keySet())
            if (be.getLevel().getBlockEntity(be.getBlockPos()) == be)
                capacity += network.getActualCapacityOf(be);
        return new float[] {stress, capacity};
    }

    static JsonObject kinetic(KineticBlockEntity k) {
        JsonObject o = new JsonObject();
        o.addProperty("speed", k.getSpeed());
        if (k instanceof com.simibubi.create.content.kinetics.crank.ValveHandleBlockEntity valve) {
            JsonObject v=new JsonObject();
            v.addProperty("selected",valve.angleInput.getValue());
            v.addProperty("in_use",valve.inUse);
            // The externally driven branch calls a client renderer, unavailable on a server.
            if (!(valve.inUse == 0 && valve.hasSource() && valve.getSpeed() != 0))
                v.addProperty("angle",valve.getIndependentAngle(0));
            else v.addProperty("angle_unavailable","externally driven angle requires client renderer");
            o.add("valve",v);
        }
        if (k instanceof com.simibubi.create.content.kinetics.chainDrive.ChainGearshiftBlockEntity chain)
            o.addProperty("chain_modifier", chain.getModifier());
        if (k instanceof com.simibubi.create.content.kinetics.motor.CreativeMotorBlockEntity motor)
            o.addProperty("speed_setting", motor.generatedSpeed.getValue());
        if (k instanceof com.simibubi.create.content.kinetics.speedController.SpeedControllerBlockEntity controller)
            o.addProperty("speed_setting", controller.targetSpeed.getValue());
        o.addProperty("theoretical", k.getTheoreticalSpeed());
        o.addProperty("overstressed", k.isOverStressed());
        o.addProperty("stress", field(k, "stress"));
        o.addProperty("capacity", field(k, "capacity"));
        if (k.network != null) {
            float[] totals = networkTotals(k);
            o.addProperty("network_stress", totals[0]);
            o.addProperty("network_capacity", totals[1]);
        }
        // calculateStressApplied/calculateAddedStressCapacity also cache their result in the
        // entity (lastStressApplied, lastCapacityProvided), which write() saves: observing must
        // not change what Create later saves, so the caches are put back.
        float lastStress = field(k, "lastStressApplied");
        float lastCapacity = field(k, "lastCapacityProvided");
        o.addProperty("impact", k.calculateStressApplied());
        o.addProperty("added_capacity", k.calculateAddedStressCapacity());
        setField(k, "lastStressApplied", lastStress);
        setField(k, "lastCapacityProvided", lastCapacity);
        o.addProperty("generated", k.getGeneratedSpeed());
        o.addProperty("has_source", k.hasSource());
        if (k.getBlockState().getBlock() instanceof GaugeBlock gauge)
            o.addProperty(
                    "comparator",
                    gauge.getAnalogOutputSignal(k.getBlockState(), k.getLevel(), k.getBlockPos()));
        if (k.sequenceContext != null) {
            String name =
                    k.sequenceContext.instruction() == SequencerInstructions.TURN_ANGLE
                            ? "sequence_angle"
                            : "sequence_distance";
            o.addProperty(name, k.sequenceContext.getEffectiveValue(k.getTheoreticalSpeed()));
        }
        if (k instanceof com.simibubi.create.content.kinetics.transmission.sequencer.SequencedGearshiftBlockEntity) {
            var tag = k.saveWithoutMetadata(k.getLevel().registryAccess());
            JsonObject run = new JsonObject();
            run.addProperty("current", tag.getInt("InstructionIndex"));
            run.addProperty("duration", tag.getInt("InstructionDuration"));
            run.addProperty("progress", tag.getFloat("InstructionProgress"));
            run.addProperty("timer", tag.getInt("Timer"));
            run.addProperty("powered_before", tag.getBoolean("PrevPowered"));
            o.add("sequencer", run);
        }
        // A clutch's or gearshift's halves: the speed each shaft face turns at.
        if (k instanceof SplitShaftBlockEntity s
                && k.getBlockState().getBlock() instanceof IRotate r) {
            JsonObject faces = new JsonObject();
            Direction.Axis axis = r.getRotationAxis(k.getBlockState());
            for (Direction d : Direction.values())
                if (d.getAxis() == axis)
                    faces.addProperty(
                            d.getSerializedName(),
                            s.getSpeed() == 0 ? 0f : s.getSpeed() * s.getRotationSpeedModifier(d));
            o.add("faces", faces);
        }
        return o;
    }

    static void setField(KineticBlockEntity k, String name, float value) {
        try {
            java.lang.reflect.Field f = KineticBlockEntity.class.getDeclaredField(name);
            f.setAccessible(true);
            f.setFloat(k, value);
        } catch (ReflectiveOperationException ex) {
            throw new RuntimeException(ex);
        }
    }

    static float field(KineticBlockEntity k, String name) {
        try {
            java.lang.reflect.Field f = KineticBlockEntity.class.getDeclaredField(name);
            f.setAccessible(true);
            return f.getFloat(k);
        } catch (ReflectiveOperationException ex) {
            throw new RuntimeException(ex);
        }
    }
}
