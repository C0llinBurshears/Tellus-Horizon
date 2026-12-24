# Tellus for Horizon

The real Earth as a Minecraft world, for [Horizon](https://github.com/horizon-rust/horizon): real mountains, sea
floors, coasts, lakes and climates, downloaded as you explore. An unofficial port of
[Tellus](https://github.com/Yucareux/Tellus) 0.8.4, rewritten in Rust.

It needs the internet.

## Play

Create a world, pick a Tellus **World Type** and press **Customize**. The four world types are the same Earth at
different starting scales: 1:30 (Tellus' own default), 1:100, 1:10 and 1:1.

Customize is laid out as Tellus' own screen: categories on the left, the terrain around the spawn in 3D on the right
(drag to turn it, scroll to zoom, `[ ]` for the whole window). **Set Spawnpoint** opens a map of the world to click on or
search. On a page, Done keeps what you changed there and Cancel takes it back. Greyed settings are ones Tellus has and
this version doesn't; point at one to see why. Settings belong to the world and can't be changed after it is made.

At 1:15 or finer the world has its real buildings, streets, paths, railways and bridges, best at 1:1: outlines and
heights are the mapped ones, with floors, stairs, doors, windows and lights inside. **Enable Buildings** and **Enable
Roads** under Structure Settings turn them off. Pick a town as the spawnpoint to begin in one.

Roads and railways that the map puts over each other cross with room to drive under, and the roads up to a bridge get
ramps where the land has none.

Trees grow only where the satellite map has tree cover, of kinds that suit the climate, or where a single tree is on
the map, and not on car parks, runways, sports pitches, fields and the like. Car parks, runways and squares are paved; **Tree Density** sets how close.
Caves, lava pools and patches of other stone are off unless you turn them on. None of Minecraft's own decoration is
used, so there are no lava lakes, geodes, giant mushrooms or snow where it is warm.

Horizon's worlds end at y 2031, so at 1:1 the tallest mountains can't be there at full height. **Fit Tall Mountains**
brings such a range down as a whole and squeezes it as little as it takes, so its peaks keep their shape. At 1:8 and
coarser every mountain fits as it is.

You start at the summit of Everest unless you choose another place. The first chunks wait for their downloads; if a
service can't be reached, the line above your hotbar says which, and chunks wait instead of being built wrong.

| Command | Does | Needs |
|---|---|---|
| `/tellus where` | Latitude, longitude, height, land cover and climate, and a button that copies the location | |
| `/tellus map` | A map of the world with where you are on it; click a place or search, then Go Here | cheats, to travel |
| `/tellus waypoint add <name>` | Saves where you stand; the same name again moves it | |
| `/tellus waypoint list` | All waypoints; click one to go there | |
| `/tellus waypoint go <name>` | Takes you there | cheats |
| `/tellus waypoint remove <name>` | Deletes it | |
| `/tellus waypoint show <true/false>` | Shows or hides the markers in the world | |
| `/tellus weather` | The real weather and sun time here | |
| `/tellus find <place>` | Searches a place by name and takes you there | cheats |
| `/tellus goto <latitude> <longitude>` | Takes you there | cheats |
| `/tellus config weather enable_realtime_time <true/false>` | The sun follows the real one | cheats |
| `/tellus config weather enable_realtime_weather <true/false>` | Rain, snow and thunder follow the real weather | cheats |

Waypoints can also be saved, picked and deleted on `/tellus map`. They show as markers in the world, with their distance
in blocks when you look at one, and are kept in the world's `data/tellus-waypoints.txt`.

The two switches are kept with the world. Maps are cached in `%LOCALAPPDATA%\tellus-horizon\cache` (`~/.cache/tellus-horizon` elsewhere). It grows as you explore
and can be deleted at any time, also from Customize > Cache.

## What it contacts

tiles.mapterhorn.com, tiles.openwaters.io and esa-worldcover.s3.eu-central-1.amazonaws.com for terrain;
overturemaps-extras-us-west-2.s3.us-west-2.amazonaws.com for buildings, roads and what lies on the ground; nominatim.openstreetmap.org for `/tellus find` and the map's search; api.open-meteo.com for weather. They see the area you explore.

## Differences from the original

Not in this version:

- Tunnels, power lines, landmarks, and Tellus' own furnished interiors and facades (B23)
- Terrain preloading (B21)
- Settings for canyons, aquifers, dripstone and the deep dark; water plants, geodes and giant mushrooms (B22)
- Tellus' own tree shapes with real canopy heights: the trees are this port's (B16)
- Structures. Horizon would place them at the height of vanilla's terrain, not the Earth's (B18)
- Distant Horizons: Horizon doesn't have it, and its own far view doesn't cover modded terrain (B20)
- Increase Height (y 10447): Horizon's worlds end at y 2031 (B19)
- Snow on the ground, and lake freezing and snow that follow real temperatures

Different:

- The preview shows the ground without trees, roads and clouds; the ranges of the sliders are this port's. (B17)
- Automatic Max Altitude leaves room for Denali, which Mercator makes the tallest place, not just for Everest.
- Coasts, lakes and rivers come from ESA WorldCover's 10 m water class. Tellus uses Overture's outlines, which also
  have rivers too narrow for a 10 m map. (B8)
- Buildings and roads both come from Overture Maps' newest map tiles. Tellus reads roads from OpenStreetMap. Where
  Overture knows no height, colour or use, the port guesses from the size. If Overture takes its tiles away, the line
  above your hotbar says so and new chunks have none. (B15)
- Biomes come from Tellus' own land cover and climate table, without its second table by ecoregion. Oceans go by
  latitude, not by measured sea temperature.
- Caves and surfaces are this port's own. (B14)
- The clock follows the sun at your longitude, not the legal time zone. (B11)
- `/tellus map` opens in your own world only, not on someone else's server.
- Ores lie at the heights Minecraft has them, so high in the mountains there are few near the surface.
- Caves and lava pools start switched off.
- High up in a warm climate the biome can be a warmer one than the table's: the game would let it snow there.

Written and tested outside the game, but not yet seen working in it: B1, B2, B3, B4, B5, B6, B7, B9, B10, B12, B15, B17. The numbers
are the rows of `PORT.md`.

## Licence

LGPL-3.0, like the original. See `NOTICE` for credits and data sources. Don't take problems with this port to Tellus'
authors.
