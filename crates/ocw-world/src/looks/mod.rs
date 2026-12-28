//! What the world looks like, without a renderer: the colours and shapes the
//! apps draw the ground, the seasons, the plants, the houses, the roads and
//! the bridges with. `ocw-render` draws with them (and re-exports them under
//! its own module names), the light geometry of the global illumination
//! ([`crate::light`]) reads its reflectances from the same functions, so the
//! light bounces off the colours the rider sees.

pub mod bridge_look;
pub mod colour;
pub mod ground;
pub mod ground_map;
pub mod house_site;
pub mod house_style;
pub mod plants;
pub mod region_look;
pub mod season;
pub mod surfaces;
pub mod wall_look;
