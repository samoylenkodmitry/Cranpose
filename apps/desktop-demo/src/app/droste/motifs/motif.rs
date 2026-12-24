// The pictures a single tile can hold.

use super::{
    super::painter::Painter,
    border::{double_ring, scalloped_ring},
    creatures::{bird, butterfly, dolphin, fish, swan},
    flowers::{daisy, star, tulips},
    places::{church, house, ship, tree, windmill},
    sprays::{carnation, fruit_bowl},
};

// The side of a tile in the units the pictures are drawn in.
pub(in super::super) const TILE_UNITS: f32 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum Motif {
    Ship,
    Windmill,
    Tulips,
    Bird,
    Fish,
    Church,
    Dolphin,
    Daisy,
    House,
    Swan,
    Tree,
    Star,
    Butterfly,
    FruitBowl,
    Carnation,
}

// What frames a picture on its tile.
enum Border {
    None,
    DoubleRing,
    ScallopedRing,
}

impl Motif {
    pub(in super::super) const ALL: [Self; 15] = [
        Self::Ship,
        Self::Windmill,
        Self::Tulips,
        Self::Bird,
        Self::Fish,
        Self::Church,
        Self::Dolphin,
        Self::Daisy,
        Self::House,
        Self::Swan,
        Self::Tree,
        Self::Star,
        Self::Butterfly,
        Self::FruitBowl,
        Self::Carnation,
    ];

    // What the picture shows, for a reader that cannot see it.
    pub(in super::super) fn name(self) -> &'static str {
        match self {
            Self::Ship => "Ship",
            Self::Windmill => "Windmill",
            Self::Tulips => "Tulips",
            Self::Bird => "Bird",
            Self::Fish => "Fish",
            Self::Church => "Church",
            Self::Dolphin => "Dolphin",
            Self::Daisy => "Daisy",
            Self::House => "House",
            Self::Swan => "Swan",
            Self::Tree => "Tree",
            Self::Star => "Star",
            Self::Butterfly => "Butterfly",
            Self::FruitBowl => "Fruit bowl",
            Self::Carnation => "Carnation",
        }
    }

    pub(in super::super) fn paint(self, painter: &mut Painter) {
        let (picture, border): (fn(&mut Painter), Border) = match self {
            Self::Ship => (ship, Border::DoubleRing),
            Self::Windmill => (windmill, Border::DoubleRing),
            Self::Tulips => (tulips, Border::DoubleRing),
            Self::Bird => (bird, Border::None),
            Self::Fish => (fish, Border::DoubleRing),
            Self::Church => (church, Border::DoubleRing),
            Self::Dolphin => (dolphin, Border::DoubleRing),
            Self::Daisy => (daisy, Border::None),
            Self::House => (house, Border::DoubleRing),
            Self::Swan => (swan, Border::ScallopedRing),
            Self::Tree => (tree, Border::ScallopedRing),
            Self::Star => (star, Border::None),
            Self::Butterfly => (butterfly, Border::ScallopedRing),
            Self::FruitBowl => (fruit_bowl, Border::DoubleRing),
            Self::Carnation => (carnation, Border::None),
        };
        picture(painter);
        match border {
            Border::None => {}
            Border::DoubleRing => double_ring(painter),
            Border::ScallopedRing => scalloped_ring(painter),
        }
    }
}
