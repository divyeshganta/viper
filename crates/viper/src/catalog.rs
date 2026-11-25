//! The game's vehicle catalog: every vehicle model, with the name and make the game shows for it,
//! and a search over them (what a vehicle picker needs).

use alloc::string::String;
use alloc::vec::Vec;

use viper_rt::engine;

use crate::{Game, Model};

/// A vehicle model the game defines, with its display name and make in the player's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VehicleModel {
    pub model: Model,
    /// The name the game shows (e.g. "Banshee"). Empty for the few models the game has no name for.
    pub name: String,
    /// The manufacturer (e.g. "Bravado"); empty if the game has none (trains, trailers, ...).
    pub make: String,
}

impl VehicleModel {
    /// "Make Name", or whichever of the two exists, or the model hash.
    pub fn label(&self) -> String {
        match (self.make.is_empty(), self.name.is_empty()) {
            (false, false) => alloc::format!("{} {}", self.make, self.name),
            (true, false) => self.name.clone(),
            (false, true) => alloc::format!("{} ({:#018x})", self.make, self.model.hash()),
            (true, true) => alloc::format!("{:#018x}", self.model.hash()),
        }
    }
}

impl Game<'_> {
    /// Every vehicle model the game defines, loaded or not, sorted by make and name. Models that
    /// aren't streamed in can still be spawned with [`Game::spawn_vehicle_cheat`].
    pub fn vehicle_models(&self) -> Vec<VehicleModel> {
        let mut list: Vec<VehicleModel> = engine::vehicle_models()
            .into_iter()
            .map(|e| VehicleModel {
                model: Model::from_hash(e.hash),
                name: engine::text(e.name_label).unwrap_or_default(),
                make: engine::text(e.make_label).unwrap_or_default(),
            })
            .collect();
        sort(&mut list);
        list
    }

    /// The vehicle models matching `query` (see [`search`]), best match first.
    pub fn find_vehicle_models(&self, query: &str) -> Vec<VehicleModel> {
        search(&self.vehicle_models(), query).into_iter().cloned().collect()
    }
}

fn sort(list: &mut [VehicleModel]) {
    list.sort_by(|a, b| {
        let key = |v: &VehicleModel| (v.name.is_empty(), v.make.to_lowercase(), v.name.to_lowercase(), v.model);
        key(a).cmp(&key(b))
    });
}

/// Searches `list` for `query`, case-insensitively, best match first:
/// 1. the name is the query (`banshee`);
/// 2. the name or the "make name" label starts with it (`bans`, `bravado ban`);
/// 3. every word of the query appears in the label (`ban bra`);
/// 4. the query is a prefix of the model hash in hex (`4892be`, `0x4892be`).
///
/// An empty query matches everything, in the list's order.
pub fn search<'a>(list: &'a [VehicleModel], query: &str) -> Vec<&'a VehicleModel> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return list.iter().collect();
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    let hex = q.strip_prefix("0x").unwrap_or(&q);
    let mut ranked: Vec<(u8, &VehicleModel)> = list
        .iter()
        .filter_map(|v| {
            let name = v.name.to_lowercase();
            let label = v.label().to_lowercase();
            let rank = if name == q {
                0
            } else if name.starts_with(&q) || label.starts_with(&q) {
                1
            } else if words.iter().all(|w| label.contains(w)) {
                2
            } else if hex.len() >= 4 && alloc::format!("{:016x}", v.model.hash()).starts_with(hex) {
                3
            } else {
                return None;
            };
            Some((rank, v))
        })
        .collect();
    // Stable: equal ranks keep the list's order.
    ranked.sort_by_key(|&(rank, _)| rank);
    ranked.into_iter().map(|(_, v)| v).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(hash: u64, make: &str, name: &str) -> VehicleModel {
        VehicleModel {
            model: Model::from_hash(hash),
            name: name.into(),
            make: make.into(),
        }
    }

    fn catalog() -> Vec<VehicleModel> {
        let mut list = alloc::vec![
            v(0x4892_be1f_9e76_de37, "Bravado", "Banshee"),
            v(0x6034_e585_c058_fd02, "Bravado", "'95 Bison 900"),
            v(0xab50_f481_7420_4e80, "Grotti", "Carbonizzare"),
            v(0x0af5_430c_4343_839e, "Blade", "500"),
            v(0x36d5_b35f_2db4_decf, "", "Freight Train"),
            v(0x1111_2222_3333_4444, "", ""),
            v(0x27169b29eb40b641, "Hauners", "Cargobob"),
        ];
        sort(&mut list);
        list
    }

    fn names(r: &[&VehicleModel]) -> Vec<String> {
        r.iter().map(|v| v.label()).collect()
    }

    #[test]
    fn sorted_by_make_then_name_unnamed_last() {
        let c = catalog();
        assert_eq!(c.first().unwrap().name, "Freight Train", "no make sorts first");
        assert_eq!(c.last().unwrap().label(), "0x1111222233334444", "no name sorts last");
    }

    #[test]
    fn exact_then_prefix_then_words_then_hash() {
        let c = catalog();
        assert_eq!(names(&search(&c, "banshee")), ["Bravado Banshee"]);
        assert_eq!(names(&search(&c, "  CAR ")), ["Grotti Carbonizzare", "Hauners Cargobob"]);
        assert_eq!(
            names(&search(&c, "bravado b")),
            ["Bravado Banshee", "Bravado '95 Bison 900"],
            "a prefix of the label beats words found in it"
        );
        assert_eq!(names(&search(&c, "900 bison")), ["Bravado '95 Bison 900"]);
        assert_eq!(names(&search(&c, "0x4892be")), ["Bravado Banshee"]);
        assert!(search(&c, "48").is_empty(), "short hex prefixes don't match everything");
        assert!(search(&c, "lamborghini").is_empty());
    }

    #[test]
    fn exact_name_beats_prefix() {
        let c = alloc::vec![v(1, "Bravado", "Buffalo STX"), v(2, "Bravado", "Buffalo")];
        assert_eq!(names(&search(&c, "buffalo")), ["Bravado Buffalo", "Bravado Buffalo STX"]);
    }

    #[test]
    fn empty_query_lists_all() {
        assert_eq!(search(&catalog(), " ").len(), catalog().len());
    }
}
