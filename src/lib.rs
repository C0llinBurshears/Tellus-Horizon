//! Tellus for Horizon: the real Earth as a Minecraft world, generated from open map data.
//!
//! A port of Tellus by Yucareux and contributors (LGPL-3.0), written from its documentation and
//! data files. PORT.md lists what it does and doesn't do.
mod biome_table;
mod climate;
mod cog;
mod commands;
mod earth;
mod generator;
mod geo;
mod heights;
mod house;
mod koppen_data;
mod koppen_data_2;
mod live;
mod map;
mod menu;
mod nature;
mod net;
mod noise;
mod overture;
mod pieces;
mod settings;
mod terrain;
mod tiles;
mod town;
mod view;
mod waypoints;

use mod_api::{
    ClientHost, Flow, Hooks, LevelLoadEvent, RegisterCommandsEvent, RegisterPresetEditorsEvent,
    Registrar, RegistrationContext, RenderFramePreEvent, RenderGuiPostEvent, RunModCommandEvent,
    ScreenCharTypedPreEvent, ScreenKeyPressedPreEvent, ScreenMouseButtonPressedPreEvent,
    ScreenMouseButtonReleasedPreEvent, ScreenMouseDraggedPreEvent, ScreenMouseScrolledPreEvent,
    ScreenRenderPostEvent, ServerAboutToStartEvent, ServerHost, ServerStoppingEvent,
    ServerTickEvent, ServerTickPhase,
};

#[derive(Default)]
struct Tellus {
    server: commands::Server,
    menu: menu::Menu,
}

#[mod_api::horizon_mod]
impl Hooks for Tellus {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        generator::register(r);
    }
    fn server_about_to_start(&self, _: &mut dyn ServerHost, _: &mut ServerAboutToStartEvent) {
        net::set_closing(false);
        generator::forget();
        self.server.reset();
        waypoints::close();
    }
    fn level_load(&self, host: &mut dyn ServerHost, _: &mut LevelLoadEvent<'_>) {
        // The first moment the world's folder is known, and before its first chunk.
        self.server.open(host);
    }
    fn server_stopping(&self, _: &mut dyn ServerHost, _: &mut ServerStoppingEvent) {
        // Generation threads may be waiting for a download; let the world close.
        net::set_closing(true);
        waypoints::close();
    }
    fn register_commands(&self, _: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        event.commands.extend(commands::usages());
    }
    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut RunModCommandEvent<'_>,
    ) -> Flow {
        self.server.run(host, event.source, event.command)
    }
    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut ServerTickEvent<'_>) {
        if matches!(event.phase, ServerTickPhase::ServerTickStart { .. }) {
            self.server.tick(host);
        }
    }

    fn register_preset_editors(
        &self,
        _: &RegistrationContext,
        event: &mut RegisterPresetEditorsEvent<'_>,
    ) {
        event.editors.extend(menu::editors());
    }
    fn render_frame_pre(&self, host: &mut dyn ClientHost, _: &mut RenderFramePreEvent) {
        self.menu.frame(host);
    }
    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        // The map covers the world, and has the waypoints itself.
        if !menu::map_is_open(host) {
            waypoints::draw(host, &mut *event.draw);
        }
    }
    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        let screen = event.screen;
        self.menu
            .draw(host, screen.id, screen.mouse, &mut *event.draw);
    }
    fn screen_mouse_button_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        self.menu
            .pressed(host, event.screen.mouse, event.button, event.modifiers)
    }
    fn screen_mouse_button_released_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        self.menu.released(host, event.button)
    }
    fn screen_mouse_dragged_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseDraggedPreEvent<'_>,
    ) -> Flow {
        self.menu.dragged(host, event.screen.mouse, event.button)
    }
    fn screen_mouse_scrolled_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        self.menu
            .scrolled(host, event.screen.mouse, event.scroll[1])
    }
    fn screen_key_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        self.menu.key(host, event.key, event.modifiers)
    }
    fn screen_char_typed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenCharTypedPreEvent<'_>,
    ) -> Flow {
        self.menu.typed(host, event.c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::ModEntry;

    /// Through Horizon's own registration: every id the world presets name exists, once.
    #[test]
    fn the_presets_name_what_the_mod_registers() {
        {
            mod_api::__private::initialize().unwrap();
            let schema = mod_api::__private::RuleSchema {
                category: &|_| false,
                position: &|_| None,
                rule_count: 0,
            };
            let mods = [ModEntry::new("tellus", Box::new(Tellus::default()))];
            mod_api::__private::install_parts(&mods, &schema, |_| false).unwrap();
            let mut generators: Vec<_> = mod_api::__private::chunk_generator_declarations()
                .into_iter()
                .map(|(id, stages, _)| {
                    assert_eq!(stages, mod_api::VanillaStages::default());
                    id
                })
                .collect();
            let mut sources: Vec<_> = mod_api::__private::biome_source_declarations()
                .into_iter()
                .map(|(id, biomes, _)| {
                    assert!(
                        biomes.len() > 20 && biomes.iter().all(|b| b.starts_with("minecraft:"))
                    );
                    id
                })
                .collect();
            generators.sort();
            sources.sort();
            assert_eq!(generators, sources);
            assert_eq!(generators.len(), 4);
            let mut presets = Vec::new();
            for (name, _) in settings::PRESETS {
                let read = |folder: &str| -> serde_json::Value {
                    let path = format!("data/tellus/{folder}/{name}.json");
                    let text =
                        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
                    serde_json::from_str(&text).unwrap()
                };
                let preset = read("worldgen/world_preset");
                let stem = &preset["dimensions"]["minecraft:overworld"];
                let id = format!("tellus:{name}");
                assert_eq!(stem["generator"]["type"], id.as_str());
                assert_eq!(stem["generator"]["biome_source"]["type"], id.as_str());
                // Horizon doesn't read a native mod's dimension type and noise settings files
                // when a world opens, so a preset must carry both itself.
                for shape in [&stem["type"], &stem["generator"]["settings"]["noise"]] {
                    let scale = terrain::Scale::new(&settings::Settings::preset(name));
                    assert_eq!(shape["min_y"], scale.min_y);
                    assert_eq!(shape["height"], scale.height);
                }
                assert!(mod_api::__private::preset_spawn_center(&id).is_some());
                presets.push(id);
            }
            presets.sort();
            assert_eq!(generators, presets);
        }
    }
}
