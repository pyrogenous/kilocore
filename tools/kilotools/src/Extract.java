// Run by `kilotools datagen` against the client jar: writes what the vanilla reports leave
// out (hardness, shapes, light, classes) as one tab-separated line per block and item.
//
//   B id name item hardness needsTool replaceable friction randomTicks classes
//   S blockId stateId opacity light flags fluid shape      (consecutive equal states are merged)
//   I id name block wallBlock
//
// A second file has what world generation needs:
//
//   C biome, then lowest and highest temperature, humidity, continentalness, erosion, depth,
//     weirdness and offset
//   F two hexadecimal digits per block state: 1 solid, 2 to 64 sturdy sides in the order of
//     Direction, 128 a full cube to bump into
//
// A third one has what mobs and block entities need:
//
//   E block type
//   M id name width height category, then the attributes max health, movement speed, attack
//     damage, armor, follow range and knockback resistance

import com.mojang.datafixers.util.Pair;
import java.io.PrintWriter;
import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.item.BlockItem;
import net.minecraft.world.item.Item;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.entity.ai.attributes.DefaultAttributes;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.phys.AABB;

public class Extract {
    static final EmptyBlockGetter NONE = EmptyBlockGetter.INSTANCE;

    static String classes(Class<?> c) {
        List<String> names = new ArrayList<>();
        for (; c != Object.class && c != null; c = c.getSuperclass()) names.add(c.getSimpleName());
        return String.join(",", names);
    }

    static String shape(BlockState s) {
        StringBuilder b = new StringBuilder();
        try {
            for (AABB a : s.getCollisionShape(NONE, BlockPos.ZERO).toAabbs()) {
                if (!b.isEmpty()) b.append(';');
                b.append(a.minX).append(',').append(a.minY).append(',').append(a.minZ).append(',')
                        .append(a.maxX).append(',').append(a.maxY).append(',').append(a.maxZ);
            }
        } catch (RuntimeException e) {
            return "0,0,0,1,1,1"; // needs a real world (block entities)
        }
        return b.isEmpty() ? "-" : b.toString();
    }

    static int flags(BlockState s) {
        int f = 0;
        if (s.isAir()) f |= 1;
        if (s.isSolidRender()) f |= 2;
        if (s.isFaceSturdy(NONE, BlockPos.ZERO, Direction.UP)) f |= 4;
        if (s.isFaceSturdy(NONE, BlockPos.ZERO, Direction.NORTH)) f |= 8;
        return f;
    }

    static void climates(PrintWriter out) throws ReflectiveOperationException {
        Class<?> c = Class.forName("net.minecraft.world.level.biome.OverworldBiomeBuilder");
        var make = c.getDeclaredConstructor();
        make.setAccessible(true);
        var add = c.getDeclaredMethod("addBiomes", Consumer.class);
        add.setAccessible(true);
        Consumer<Pair<Climate.ParameterPoint, ResourceKey<Biome>>> line = p -> {
            Climate.ParameterPoint at = p.getFirst();
            StringBuilder b = new StringBuilder("C\t" + p.getSecond().identifier().getPath());
            for (Climate.Parameter r : List.of(at.temperature(), at.humidity(), at.continentalness(),
                    at.erosion(), at.depth(), at.weirdness()))
                b.append('\t').append(r.min()).append('\t').append(r.max());
            out.println(b.append('\t').append(at.offset()).append('\t').append(at.offset()));
        };
        add.invoke(make.newInstance(), line);
    }

    static void states(PrintWriter out) {
        StringBuilder b = new StringBuilder("F\t");
        for (BlockState s : Block.BLOCK_STATE_REGISTRY) {
            int f = s.isSolid() ? 1 : 0;
            for (Direction d : Direction.values())
                if (s.isFaceSturdy(NONE, BlockPos.ZERO, d)) f |= 2 << d.ordinal();
            if (s.isCollisionShapeFullBlock(NONE, BlockPos.ZERO)) f |= 128;
            b.append(String.format("%02x", f));
        }
        out.println(b);
    }

    @SuppressWarnings("unchecked")
    static void rules(PrintWriter out) {
        for (var t : BuiltInRegistries.BLOCK_ENTITY_TYPE)
            for (Block b : BuiltInRegistries.BLOCK)
                if (t.isValid(b.defaultBlockState())) out.println("E\t" + BuiltInRegistries.BLOCK.getId(b) + "\t"
                        + BuiltInRegistries.BLOCK_ENTITY_TYPE.getId(t));
        for (EntityType<?> t : BuiltInRegistries.ENTITY_TYPE) {
            if (!DefaultAttributes.hasSupplier(t)) continue;
            var a = DefaultAttributes.getSupplier((EntityType<? extends LivingEntity>) t);
            StringBuilder s = new StringBuilder("M\t" + BuiltInRegistries.ENTITY_TYPE.getId(t) + "\t"
                    + EntityType.getKey(t).getPath() + "\t" + t.getWidth() + "\t" + t.getHeight() + "\t"
                    + t.getCategory().getName());
            for (var at : List.of(Attributes.MAX_HEALTH, Attributes.MOVEMENT_SPEED, Attributes.ATTACK_DAMAGE,
                    Attributes.ARMOR, Attributes.FOLLOW_RANGE, Attributes.KNOCKBACK_RESISTANCE))
                s.append('\t').append(a.hasAttribute(at) ? a.getBaseValue(at) : 0.0);
            out.println(s);
        }
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try (PrintWriter out = new PrintWriter(args[0], "UTF-8")) {
            for (Block b : BuiltInRegistries.BLOCK) {
                int id = BuiltInRegistries.BLOCK.getId(b);
                BlockState d = b.defaultBlockState();
                Item item = b.asItem();
                out.println(String.join("\t", "B", "" + id, "" + BuiltInRegistries.BLOCK.getKey(b),
                        "" + BuiltInRegistries.ITEM.getId(item), "" + d.getDestroySpeed(NONE, BlockPos.ZERO),
                        "" + d.requiresCorrectToolForDrops(), "" + d.canBeReplaced(), "" + b.getFriction(),
                        "" + d.isRandomlyTicking(), classes(b.getClass())));
                String last = "";
                for (BlockState s : b.getStateDefinition().getPossibleStates()) {
                    String fluid = s.getFluidState().isEmpty() ? "-"
                            : BuiltInRegistries.FLUID.getKey(s.getFluidState().getType()).getPath();
                    String line = String.join("\t", "" + s.getLightDampening(), "" + s.getLightEmission(),
                            "" + flags(s), fluid, shape(s));
                    if (!line.equals(last)) out.println("S\t" + id + "\t" + Block.getId(s) + "\t" + line);
                    last = line;
                }
            }
            for (Item i : BuiltInRegistries.ITEM) {
                int block = -1, wall = -1;
                if (i instanceof BlockItem bi) {
                    block = BuiltInRegistries.BLOCK.getId(bi.getBlock());
                    try {
                        Class<?> c = i.getClass();
                        while (c != null && !c.getSimpleName().equals("StandingAndWallBlockItem")) c = c.getSuperclass();
                        if (c != null) {
                            var f = c.getDeclaredField("wallBlock");
                            f.setAccessible(true);
                            wall = BuiltInRegistries.BLOCK.getId((Block) f.get(i));
                        }
                    } catch (ReflectiveOperationException e) {
                        throw new RuntimeException(e);
                    }
                }
                out.println(String.join("\t", "I", "" + BuiltInRegistries.ITEM.getId(i),
                        "" + BuiltInRegistries.ITEM.getKey(i), "" + block, "" + wall));
            }
        }
        try (PrintWriter out = new PrintWriter(args[1], "UTF-8")) {
            climates(out);
            states(out);
        }
        try (PrintWriter out = new PrintWriter(args[2], "UTF-8")) {
            rules(out);
        }
        System.exit(0);
    }
}
