//! The blocks that people build with.

macro_rules! pieces {
    ($($name:ident = $id:literal $([$($key:literal = $value:literal),*])?;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum Piece { $($name),* }
        /// Each piece's block and the properties that differ from the block's own.
        pub static PIECES: &[(&str, &[(&str, &str)])] = &[
            $((concat!("minecraft:", $id), &[$($(($key, $value)),*)?])),*
        ];
        #[cfg(test)]
        impl Piece {
            pub const ALL: &[Self] = &[$(Self::$name),*];
        }
    };
}

pieces! {
    Air = "air";
    BlackConcrete = "black_concrete";
    GrayConcrete = "gray_concrete";
    LightGrayConcrete = "light_gray_concrete";
    WhiteConcrete = "white_concrete";
    YellowConcrete = "yellow_concrete";
    RedConcrete = "red_concrete";
    BlueConcrete = "blue_concrete";
    GreenConcrete = "green_concrete";
    SmoothStone = "smooth_stone";
    StoneBricks = "stone_bricks";
    Cobblestone = "cobblestone";
    Bricks = "bricks";
    NetherBricks = "nether_bricks";
    MudBricks = "mud_bricks";
    Andesite = "polished_andesite";
    Quartz = "smooth_quartz";
    Sandstone = "smooth_sandstone";
    Terracotta = "terracotta";
    WhiteTerracotta = "white_terracotta";
    LightGrayTerracotta = "light_gray_terracotta";
    GrayTerracotta = "gray_terracotta";
    BrownTerracotta = "brown_terracotta";
    OrangeTerracotta = "orange_terracotta";
    YellowTerracotta = "yellow_terracotta";
    DeepslateTiles = "deepslate_tiles";
    Copper = "oxidized_cut_copper";
    Iron = "iron_block";
    OakPlanks = "oak_planks";
    SprucePlanks = "spruce_planks";
    BirchPlanks = "birch_planks";
    DarkOakPlanks = "dark_oak_planks";
    HayBlock = "hay_block";
    GrassBlock = "grass_block";
    Glass = "glass";
    GrayGlass = "gray_stained_glass";
    LightGrayGlass = "light_gray_stained_glass";
    BlueGlass = "light_blue_stained_glass";
    Gravel = "gravel";
    CoarseDirt = "coarse_dirt";
    DirtPath = "dirt_path";
    Post = "stone_brick_wall";
    Lamp = "lantern";
    CeilingLamp = "lantern" ["hanging" = "true"];
    Bookshelf = "bookshelf";
    CraftingTable = "crafting_table";
    Loom = "loom";
    Cauldron = "cauldron";
    GrayCarpet = "gray_carpet";
    RedCarpet = "red_carpet";
    RailZ = "rail" ["shape" = "north_south"];
    RailX = "rail" ["shape" = "east_west"];
    RailSouthEast = "rail" ["shape" = "south_east"];
    RailSouthWest = "rail" ["shape" = "south_west"];
    RailNorthWest = "rail" ["shape" = "north_west"];
    RailNorthEast = "rail" ["shape" = "north_east"];
    RailUpEast = "rail" ["shape" = "ascending_east"];
    RailUpWest = "rail" ["shape" = "ascending_west"];
    RailUpSouth = "rail" ["shape" = "ascending_south"];
    RailUpNorth = "rail" ["shape" = "ascending_north"];
    LadderEast = "ladder" ["facing" = "east"];
    LadderWest = "ladder" ["facing" = "west"];
    LadderSouth = "ladder" ["facing" = "south"];
    LadderNorth = "ladder" ["facing" = "north"];
    StairEast = "oak_stairs" ["facing" = "east"];
    StairWest = "oak_stairs" ["facing" = "west"];
    StairSouth = "oak_stairs" ["facing" = "south"];
    StairNorth = "oak_stairs" ["facing" = "north"];
    DoorEast = "oak_door" ["facing" = "east", "half" = "lower"];
    DoorWest = "oak_door" ["facing" = "west", "half" = "lower"];
    DoorSouth = "oak_door" ["facing" = "south", "half" = "lower"];
    DoorNorth = "oak_door" ["facing" = "north", "half" = "lower"];
    DoorEastTop = "oak_door" ["facing" = "east", "half" = "upper"];
    DoorWestTop = "oak_door" ["facing" = "west", "half" = "upper"];
    DoorSouthTop = "oak_door" ["facing" = "south", "half" = "upper"];
    DoorNorthTop = "oak_door" ["facing" = "north", "half" = "upper"];
    OakLog = "oak_log";
    BirchLog = "birch_log";
    SpruceLog = "spruce_log";
    JungleLog = "jungle_log";
    AcaciaLog = "acacia_log";
    MangroveLog = "mangrove_log";
    OakLeaves = "oak_leaves" ["distance" = "1"];
    BirchLeaves = "birch_leaves" ["distance" = "1"];
    SpruceLeaves = "spruce_leaves" ["distance" = "1"];
    JungleLeaves = "jungle_leaves" ["distance" = "1"];
    AcaciaLeaves = "acacia_leaves" ["distance" = "1"];
    MangroveLeaves = "mangrove_leaves" ["distance" = "1"];
    ShortGrass = "short_grass";
    Fern = "fern";
    DeadBush = "dead_bush";
    Dandelion = "dandelion";
    Poppy = "poppy";
    Ice = "ice";
}

/// East, west, south and north, the order of the pieces that face somewhere.
pub const SIDES: [[i32; 2]; 4] = [[1, 0], [-1, 0], [0, 1], [0, -1]];
use Piece::*;
pub const LADDERS: [Piece; 4] = [LadderEast, LadderWest, LadderSouth, LadderNorth];
pub const STAIRS: [Piece; 4] = [StairEast, StairWest, StairSouth, StairNorth];
pub const DOORS: [[Piece; 2]; 4] = [
    [DoorEast, DoorEastTop],
    [DoorWest, DoorWestTop],
    [DoorSouth, DoorSouthTop],
    [DoorNorth, DoorNorthTop],
];

/// Blocks for walls and roofs, by the colour they have from afar.
const COLOURS: [([i32; 3], Piece); 22] = [
    ([8, 10, 15], BlackConcrete),
    ([55, 58, 62], GrayConcrete),
    ([125, 125, 115], LightGrayConcrete),
    ([207, 213, 214], WhiteConcrete),
    ([241, 175, 21], YellowConcrete),
    ([142, 33, 33], RedConcrete),
    ([45, 47, 143], BlueConcrete),
    ([73, 91, 36], GreenConcrete),
    ([159, 159, 159], SmoothStone),
    ([151, 98, 83], Bricks),
    ([44, 22, 26], NetherBricks),
    ([137, 104, 79], MudBricks),
    ([236, 230, 223], Quartz),
    ([224, 214, 170], Sandstone),
    ([152, 94, 68], Terracotta),
    ([210, 178, 161], WhiteTerracotta),
    ([135, 107, 98], LightGrayTerracotta),
    ([58, 42, 36], GrayTerracotta),
    ([77, 51, 36], BrownTerracotta),
    ([162, 84, 38], OrangeTerracotta),
    ([186, 133, 35], YellowTerracotta),
    ([82, 163, 133], Copper),
];
/// The block nearest to a colour written as `#rgb` or `#rrggbb`.
pub fn coloured(hex: &str) -> Option<Piece> {
    let digits = hex.strip_prefix('#')?;
    let at = |i: usize| {
        let part = match digits.len() {
            3 => digits.get(i..=i)?.repeat(2),
            6 => digits.get(i * 2..i * 2 + 2)?.to_owned(),
            _ => return None,
        };
        i32::from_str_radix(&part, 16).ok()
    };
    let rgb = [at(0)?, at(1)?, at(2)?];
    let far = |c: &[i32; 3]| (0..3).map(|i| (c[i] - rgb[i]).pow(2)).sum::<i32>();
    COLOURS.iter().min_by_key(|(c, _)| far(c)).map(|(_, p)| *p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_find_their_blocks() {
        assert_eq!(coloured("#ffffff"), Some(Quartz));
        assert_eq!(coloured("#900"), Some(RedConcrete));
        assert_eq!(coloured("#99604f"), Some(Bricks));
        for bad in ["red", "#12", "#12345é", "#ggg", ""] {
            assert_eq!(coloured(bad), None);
        }
        assert_eq!(PIECES.len(), Piece::ALL.len());
        assert_eq!(PIECES[LadderNorth as usize].1, [("facing", "north")]);
    }
}
