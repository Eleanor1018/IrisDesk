//! Optional desktop-only refinement. Ready and Pull bind an idle source and
//! decoder sample without relying on synchronized clocks or video/data ordering.
//! Pixels only travel on the independently paced reliable bulk stream.
use crate::transfer::Chunk;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Detail {
    Ready {
        screen: u64,
        sample: u64,
    },
    Pull {
        screen: u64,
        sample: u64,
    },
    Tiles {
        screen: u64,
        sample: u64,
        width: u16,
        height: u16,
        size: u16,
        pixels: Chunk,
    },
}

impl Detail {
    pub fn screen(&self) -> u64 {
        match self {
            Self::Ready { screen, .. } | Self::Pull { screen, .. } | Self::Tiles { screen, .. } => {
                *screen
            }
        }
    }
}
