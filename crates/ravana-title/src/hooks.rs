//! Where a known build keeps the functions Ravana puts its own code in
//! place of, and the globals that code reads: each function's offset from
//! the image's base, its first whole instructions, compared byte for byte
//! before a jump is written over them, and what it does.

use crate::identity;

mod allotments;
mod camera;
mod combined;
mod constants;
mod copy_back;
mod frame_loop;
mod game_settings;
mod heap;
mod interface;
mod keyboard;
mod levels;
mod loaded;
mod map;
mod menus;
mod movies;
mod passes;
mod phases;
mod rain;
mod releases;
mod scripts;
mod settings;
mod shape;
mod slots;
mod streamed;
mod structures;
mod subscriptions;
mod tables;
mod title_jobs;
mod unbuilt;
mod video;
mod views;
mod waits;
mod weather;

pub use allotments::{AllotmentSites, Rewrite};
pub use camera::{
    FACTORS as CAMERA_FACTORS, HELD_AT as CAMERA_HELD_AT, LOOK_ON as CAMERA_LOOK_ON,
    LOOKING as CAMERA_LOOKING, LookInput, STRENGTH as CAMERA_STRENGTH,
    SWING_ANGLES as CAMERA_SWING_ANGLES, SWING_COPY as CAMERA_SWING_COPY,
    SWING_OUTPUT as CAMERA_SWING_OUTPUT, SWING_SHARE as CAMERA_SWING_SHARE,
    SWING_SPRINGS as CAMERA_SWING_SPRINGS, TURN as CAMERA_TURN, ZOOM as CAMERA_ZOOM,
};
pub use combined::{BufferLayout, WriteCombinedWrites};
pub use constants::{ALIGN_16, ALIGN_256, ConstantUploads};
pub use copy_back::{CallSite, CopyBack, CopyBackCalls, CopyBackGlobals};
pub use frame_loop::FrameLoop;
pub use game_settings::{
    Choice, GameSetting, Group, Storage, Takes, check_settings, checked, offered,
};
pub use heap::{FrameHeaps, HeapEvents, MaterialInstances, RecordPool, TransientPages, ViewItems};
pub use interface::{InterfaceMovies, NAME_CHARS, NO_BORDER, SCALE_MODES, VIEWPORT_WORDS};
pub use keyboard::{
    CONTEXT_FRESH, FOUND_GROUPS, FOUND_PLACE, KEYBOARD_BUTTONS, KEYBOARD_COMBOS, KeyboardCall,
    KeyboardCalls, KeyboardSites, MAPPING_CONTEXT, MAPPING_RESULTS, MAPPING_STAMP, MAPPING_STATES,
    MAPPING_STATES_COUNT, MAPPING_STATES_ROOM, RECORD_OUT, SUBSCRIPTION_DEVICE, SUBSCRIPTION_SIZE,
    SUBSCRIPTIONS,
};
pub use levels::{JobCounts, LevelCalls, LevelGlobals, MipLevels, READ_BACK_HASH};
pub use loaded::{LoadedCalls, LoadedGlobals, LoadedTextures};
pub use map::{
    CAMERA_CURSOR_MODE as MAP_CAMERA_CURSOR_MODE, CAMERA_DEPTH as MAP_CAMERA_DEPTH,
    CAMERA_EASE as MAP_CAMERA_EASE, CAMERA_HEADING as MAP_CAMERA_HEADING,
    CAMERA_INTERIOR as MAP_CAMERA_INTERIOR, CAMERA_OPENING as MAP_CAMERA_OPENING,
    CAMERA_VIEWPORT as MAP_CAMERA_VIEWPORT, CAMERA_ZOOM as MAP_CAMERA_ZOOM,
    HANDLER_ACTIVE as MAP_HANDLER_ACTIVE, HANDLER_BINDING as MAP_HANDLER_BINDING,
    HANDLER_CURSOR as MAP_HANDLER_CURSOR, HANDLER_HOLDER as MAP_HANDLER_HOLDER,
    HOLDER_WIDGET as MAP_HOLDER_WIDGET, MANAGER_LOCKED as MAP_MANAGER_LOCKED, MapCall, MapCalls,
    MapSites, WIDGET_FLAGS as MAP_WIDGET_FLAGS, WIDGET_SHOWN as MAP_WIDGET_SHOWN,
};
pub use menus::{
    CONTROLLER as MENU_CONTROLLER, FOCUS_HOLDER as MENU_FOCUS_HOLDER,
    FOCUS_INPUT as MENU_FOCUS_INPUT, FocusLayout, HOLDER_WIDGET as MENU_HOLDER_WIDGET,
    INPUT_ON as MENU_INPUT_ON, MANAGER as MENU_MANAGER, MenuCall, MenuCalls, MenuSites,
    SCREEN_FOCUS as MENU_SCREEN_FOCUS, SCREEN_KIND as MENU_SCREEN_KIND,
    WIDGET_CHILD_COUNT as MENU_WIDGET_CHILD_COUNT, WIDGET_CHILDREN as MENU_WIDGET_CHILDREN,
    WIDGET_FLAGS as MENU_WIDGET_FLAGS, WIDGET_PARENT as MENU_WIDGET_PARENT,
    WIDGET_SHOWN as MENU_WIDGET_SHOWN,
};
pub use movies::{
    CLIP_HANDLE, CLIP_HASH, CLIP_PLAYER, MAKE_HASH, MAKE_KIND, MAKE_SOURCE, MovieCards, MovieClips,
    NOT_CARDS, PLAYER_FRAME, PLAYER_FRAMES, PLAYER_RATE, PLAYER_STATE as CARD_STATE, PLAYER_SYNC,
    PLAYING as CARD_PLAYING, SLOT_FLAGS, SLOT_HASH, SLOT_PLAYER, SLOT_SOURCE, SLOT_TYPE,
    SLOT_USERS,
};
pub use passes::{GRAPH_LIST_BYTES, Passes, RECORD_NUMBER, RECORD_OBJECT};
pub use phases::RenderPhases;
pub use rain::RainRange;
pub use releases::{MAP_CHUNK_BYTES, MAP_CHUNKS, PagerReleases};
pub use scripts::{
    INSTANCE_ID, SCRIPT_ID_NOW, SCRIPT_THREAD_NOW, SCRIPTS_READY, ScriptCalls, THREAD_CALLS,
    THREAD_INSTANCE,
};
pub use settings::{
    BLOCK_SIZE, LOWEST_QUALITY, LightGates, LiveChanges, RayFields, SettingsManager,
};
pub use shape::ShapeGlobals;
pub use slots::SlotFree;
pub use streamed::VertexCopyFills;
pub use structures::{ARENA_HANDED_OUT, ARENA_OWNS, Arena as StructureArena, StructureMemory};
pub use subscriptions::{Unsubscribe, Unsubscribes};
pub use tables::{TableFills, TableLayout};
pub use title_jobs::TitleJobs;
pub use unbuilt::UnbuiltWork;
pub use video::{
    PLANE_BYTES, PLANES, PLAYER_OWN_TEXTURES, PLAYER_PLANES, PLAYER_SET, PLAYER_STATE, PLAYING,
    SET_BYTES, SETS, VideoPlanes,
};
pub use views::{MATRIX as VIEW_MATRIX, PLANES as VIEW_PLANES, ViewRecords};
pub use waits::{
    DEVICE_LOST, FENCE_VALUE_METHOD, ID_VALUE_MASK, REACHED_BIT, RING_ONE_FREE, Waits,
};
pub use weather::{
    DATA_RAIN as WEATHER_DATA_RAIN, DATA_SECOND as WEATHER_DATA_SECOND,
    TYPE_BYTES as WEATHER_TYPE_BYTES, TYPE_DATA as WEATHER_TYPE_DATA, Weather,
};

/// A function of the game's that Ravana's code takes the place of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Function {
    /// Its offset from the image's base.
    pub offset: usize,
    /// Its first whole instructions, five bytes or more, none a relative
    /// branch or a branch's target: what a jump written at its start
    /// covers.
    pub start: &'static [u8],
    /// The offsets in `start` of the 32-bit displacements of RIP-relative
    /// operands.
    pub moved: &'static [usize],
}

/// The game's streaming pager, which hands streamed resources memory in
/// two windows of its own, one the processor reads and one the card reads,
/// with pool pages mapped under both: every call the rest of the game
/// makes into it for memory, the read-back that chooses between a copy
/// and a read in place by its windows, and the lock and counters the
/// calls keep. Ravana replaces the functions whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamPager {
    /// `init(window_size, pool_size) -> bool`: reserves the windows, or
    /// takes the ones the boot reserved, then the pool's pages, its view
    /// and the pager's copy queue; false when window A is set already.
    /// Called once, at the graphics start, after the device is made.
    pub init: Function,
    /// `map(commands, map) -> bool`: memory for every chunk of a resource
    /// map, or for none; under the pager's lock.
    pub map: Function,
    /// `unmap(commands, map)`: a resource map's chunks given back; under
    /// the pager's lock.
    pub unmap: Function,
    /// `span(address, size) -> u64`: a storage read's destination as a
    /// span of pool pages, 0 for none, when the read names the address.
    pub span: Function,
    /// `read_back(item) -> u64`: sizes a texture's read-back and says
    /// where the processor reads it, a copy in the general heap when one
    /// is wanted and the windows differ, else the texture's memory moved
    /// from window B to window A.
    pub read_back: Function,
    /// The functions the read-back calls.
    pub read_back_calls: ReadBackCalls,
    /// `alloc_block(size) -> address`, under the pager's lock: a block of
    /// window A holding `size` bytes, a power of two of 64 KiB pages from
    /// the pool's buddy allocator, or 0. Texture levels' memory comes from
    /// it, past the resource maps, and the pool's count is its caller's.
    pub alloc_block: Function,
    /// `free_block(address, size)`, under the pager's lock: the block at
    /// `address` given back; an address outside window A is let be.
    pub free_block: Function,
    /// `pages_busy(address, size) -> bool`: whether a pool page under the
    /// range is still busy, before texture levels there are let go.
    pub pages_busy: Function,
    /// `page_command(commands, kind, address, size)`, under the pager's
    /// lock: marks the pool pages under the range with one of six states
    /// and records the mapping their windows' pages want for the pager's
    /// copy queue; through a stream device's method, after a block for
    /// texture levels is handed out and before it goes back.
    pub page_command: Function,
    /// `write_back(map)`, which every place function of the streaming
    /// stores ends with, on the resource's map once the resource is built:
    /// while the windows are one it writes back every cache line of the
    /// map's card chunks, for the console's card to see what its processor
    /// wrote, and otherwise does nothing.
    pub write_back: Function,
    /// `charge(bytes) -> bool`, under the pager's lock: the pool's use with
    /// `bytes` more when it stays within the budget, else the starved byte
    /// set; the mip streaming's jobs count their texture levels through
    /// it.
    pub charge: Function,
    /// The pager's lock.
    pub lock: usize,
    /// The functions that take and give the lock, each given its address.
    pub take_lock: usize,
    /// See [`StreamPager::take_lock`].
    pub give_lock: usize,
    /// The pool's bytes in use, eight bytes, written under the lock.
    pub used: usize,
    /// The pool's budget, eight bytes.
    pub budget: usize,
    /// A byte set when a map is refused for the budget.
    pub starved: usize,
    /// The highest the bytes in use stood, eight bytes.
    pub peak: usize,
    /// The ten category budgets, eight bytes each, set with the pool's.
    pub categories: usize,
    /// The window the boot reserved, and its size, which takes the place
    /// of the init's.
    pub reserved: usize,
    /// See [`StreamPager::reserved`].
    pub reserved_size: usize,
    /// Window A's base, the processor's.
    pub window_a: usize,
    /// The bytes of each window.
    pub window_size: usize,
    /// Window B's base, the card's.
    pub window_b: usize,
}

/// The game's functions the read-back calls, as offsets from the image's
/// base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadBackCalls {
    /// `fn(format) -> format`, for formats 20, 40, 55 and 118.
    pub substitute: usize,
    /// `fn(dimension, format, 0) -> blocks`.
    pub blocks: usize,
    /// `fn(format) -> bits` per element.
    pub bits: usize,
    /// `fn(&key) -> layout` and `fn(item, layout)`: the layout the item
    /// reads through, made and set.
    pub layout: usize,
    /// See [`ReadBackCalls::layout`].
    pub set_layout: usize,
    /// `fn(attributes, flags) -> bool`: whether a copy is wanted.
    pub copy_wanted: usize,
    /// `fn(size) -> memory`, sixteen-byte aligned, from the general heap.
    pub new16: usize,
    /// `fn(&description) -> bytes` of a plain texture.
    pub plain_size: usize,
}

/// The functions and globals of one build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hooks {
    /// The streaming pager.
    pub stream_pager: StreamPager,
    /// The statements that a range of the graphics heap is written.
    pub heap_events: HeapEvents,
    /// The writes into the write-combined heap.
    pub write_combined: WriteCombinedWrites,
    /// The settings manager and the ray tracing fields of its blocks.
    pub settings: SettingsManager,
    /// The memory of the ray-tracing structures.
    pub structure_memory: StructureMemory,
    /// The mip streaming.
    pub mip_levels: MipLevels,
    /// The loaded textures.
    pub loaded_textures: LoadedTextures,
    /// The making of the render phases.
    pub render_phases: RenderPhases,
    /// The streaming pager's statements that memory is given back.
    pub pager_releases: PagerReleases,
    /// The fills of vertex copies.
    pub vertex_copy_fills: VertexCopyFills,
    /// Where the uploads of constant buffers pass their alignment.
    pub constant_uploads: ConstantUploads,
    /// The fills of descriptor tables.
    pub table_fills: TableFills,
    /// The functions the game waits in or hands its work over through.
    pub waits: Waits,
    /// The ray-tracing work only the game's structures need.
    pub unbuilt_work: UnbuiltWork,
    /// The view heap's pool of single views giving a slot back.
    pub slot_free: SlotFree,
    /// The video player's write-back of a decoded set of planes.
    pub video_planes: VideoPlanes,
    /// The script engine's call into a program and two functions programs
    /// call, for the key that ends the player's life.
    pub script_calls: ScriptCalls,
    /// The render phases' records as the game runs them.
    pub passes: Passes,
    /// The movie slots' update and the timelines' clock.
    pub movie_cards: MovieCards,
    /// The timeline clips that show movies, and the movie system's calls by
    /// handle.
    pub movie_clips: MovieClips,
    /// The processor's views of textures the card writes.
    pub copy_back: CopyBack,
    /// The look input both player cameras fill their turn from, and the
    /// vehicles' cameras' swing back.
    pub look_input: LookInput,
    /// The world map's input update, camera and cursor.
    pub map: MapSites,
    /// The menus' focus loop and the interface's functions that move the
    /// focus.
    pub menus: MenuSites,
    /// The control system's input update and the functions that give its
    /// inputs mappings on the game's keyboard device.
    pub keyboard: KeyboardSites,
    /// The game's code a streamed buffer's allotment needs changed.
    pub allotment_sites: AllotmentSites,
    /// The view records the game's post-processing takes the camera of
    /// the frame it upscales from.
    pub view_records: ViewRecords,
    /// The rain collision phase's prepare and the height map build's
    /// reads of the phase's height range.
    pub rain_range: RainRange,
    /// The weather manager's globals.
    pub weather: Weather,
    /// The globals that tell the shape the game draws for.
    pub shape_globals: ShapeGlobals,
    /// The interface movies' scale mode and viewport setters.
    pub interface_movies: InterfaceMovies,
    /// The unsubscribes of the game's registries of subscribers.
    pub unsubscribes: Unsubscribes,
    /// The frame loop's tick and frame token post.
    pub frame_loop: FrameLoop,
    /// Four small functions run many times a frame, which Ravana's own
    /// replace whole.
    pub title_jobs: TitleJobs,
}

/// Four pushes: r15, r14, r13 and r12.
const PUSH_R15_R14_R13_R12: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];

/// Four pushes: r14, rsi, rdi and rbx.
pub(crate) const PUSH_R14_RSI_RDI_RBX: &[u8] = &[0x41, 0x56, 0x56, 0x57, 0x53];

/// Three pushes: r15, r14 and r13.
const PUSH_R15_R14_R13: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55];

/// Six pushes: r15, r14, rsi, rdi, rbp and rbx.
const PUSH_R15_R14_RSI_RDI_RBP_RBX: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];

/// Build 1.0.2.1.
const HOOKS_1_0_2_1: Hooks = Hooks {
    stream_pager: StreamPager {
        init: Function {
            offset: 0x1E6_C110,
            start: PUSH_R15_R14_R13_R12,
            moved: &[],
        },
        map: Function {
            offset: 0x14_C640,
            start: PUSH_R14_RSI_RDI_RBX,
            moved: &[],
        },
        unmap: Function {
            offset: 0x4F8_ED40,
            start: PUSH_R15_R14_R13,
            moved: &[],
        },
        span: Function {
            offset: 0x4FF_D920,
            start: PUSH_R14_RSI_RDI_RBX,
            moved: &[],
        },
        read_back: Function {
            offset: 0x97_99E0,
            start: PUSH_R15_R14_RSI_RDI_RBP_RBX,
            moved: &[],
        },
        read_back_calls: ReadBackCalls {
            substitute: 0x248_4B20,
            blocks: 0x515_1F10,
            bits: 0x4D9_F3C0,
            layout: 0x97_9BC0,
            set_layout: 0x19_C380,
            copy_wanted: 0x4F6_68F0,
            new16: 0x4F9_7130,
            plain_size: 0x97_9820,
        },
        alloc_block: Function {
            offset: 0x221_B9E0,
            start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28],
            moved: &[],
        },
        free_block: Function {
            offset: 0x4F8_F330,
            start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20],
            moved: &[],
        },
        pages_busy: Function {
            offset: 0x4FD_2870,
            start: PUSH_R14_RSI_RDI_RBX,
            moved: &[],
        },
        page_command: Function {
            offset: 0xF_7C20,
            start: PUSH_R14_RSI_RDI_RBX,
            moved: &[],
        },
        write_back: Function {
            offset: 0x50F_75C0,
            start: &[0x48, 0x8B, 0x05, 0xF9, 0x64, 0xD2, 0x04],
            moved: &[3],
        },
        charge: Function {
            offset: 0x221_C0C0,
            start: &[0x56, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE],
            moved: &[],
        },
        lock: 0x71B_FAD8,
        take_lock: 0x4B40,
        give_lock: 0x4D9_DAB0,
        used: 0x98D_26D8,
        budget: 0x9C3_E060,
        starved: 0x98D_26D0,
        peak: 0x75D_DB98,
        categories: 0x98D_26E0,
        reserved: 0x71B_F970,
        reserved_size: 0x71B_F980,
        window_a: 0x9E1_DAC0,
        window_size: 0x9E1_DAC8,
        window_b: 0x9E1_DAD0,
    },
    heap_events: heap::HEAP_EVENTS_1_0_2_1,
    write_combined: combined::WRITE_COMBINED_1_0_2_1,
    settings: settings::SETTINGS_1_0_2_1,
    structure_memory: structures::STRUCTURE_MEMORY_1_0_2_1,
    mip_levels: levels::MIP_LEVELS_1_0_2_1,
    loaded_textures: loaded::LOADED_TEXTURES_1_0_2_1,
    render_phases: phases::RENDER_PHASES_1_0_2_1,
    pager_releases: releases::PAGER_RELEASES_1_0_2_1,
    vertex_copy_fills: streamed::VERTEX_COPY_FILLS_1_0_2_1,
    constant_uploads: constants::CONSTANT_UPLOADS_1_0_2_1,
    table_fills: tables::TABLE_FILLS_1_0_2_1,
    waits: waits::WAITS_1_0_2_1,
    unbuilt_work: unbuilt::UNBUILT_WORK_1_0_2_1,
    slot_free: slots::SLOT_FREE_1_0_2_1,
    video_planes: video::VIDEO_PLANES_1_0_2_1,
    script_calls: scripts::SCRIPT_CALLS_1_0_2_1,
    passes: passes::PASSES_1_0_2_1,
    movie_cards: movies::MOVIE_CARDS_1_0_2_1,
    movie_clips: movies::MOVIE_CLIPS_1_0_2_1,
    copy_back: copy_back::COPY_BACK_1_0_2_1,
    look_input: camera::LOOK_INPUT_1_0_2_1,
    map: map::MAP_1_0_2_1,
    menus: menus::MENUS_1_0_2_1,
    keyboard: keyboard::KEYBOARD_1_0_2_1,
    allotment_sites: allotments::ALLOTMENT_SITES_1_0_2_1,
    view_records: views::VIEW_RECORDS_1_0_2_1,
    rain_range: rain::RAIN_RANGE_1_0_2_1,
    weather: weather::WEATHER_1_0_2_1,
    shape_globals: shape::SHAPE_GLOBALS_1_0_2_1,
    interface_movies: interface::INTERFACE_MOVIES_1_0_2_1,
    unsubscribes: subscriptions::UNSUBSCRIBES_1_0_2_1,
    frame_loop: frame_loop::FRAME_LOOP_1_0_2_1,
    title_jobs: title_jobs::TITLE_JOBS_1_0_2_1,
};

/// The functions and globals of the build whose executable hashes to
/// `blake3`, any case; `None` for a build Ravana does not know.
pub fn hooks(blake3: &str) -> Option<&'static Hooks> {
    let build = identity::identify(blake3)?;
    (build.version == "1.0.2.1").then_some(&HOOKS_1_0_2_1)
}

impl StreamPager {
    /// The functions Ravana replaces, in the order it replaces them, each
    /// with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 9] {
        [
            ("init", self.init),
            ("map", self.map),
            ("unmap", self.unmap),
            ("span", self.span),
            ("read-back", self.read_back),
            ("block", self.alloc_block),
            ("block release", self.free_block),
            ("busy pages", self.pages_busy),
            ("page command", self.page_command),
        ]
    }

    /// Checks every function of the image at `base` with `holds`, which
    /// says whether the bytes at an address are the ones given: the first
    /// whose start differs, as its offset from the base, or `None` when
    /// all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::{HOOKS_1_0_2_1, hooks};
    use crate::identity::KNOWN_BUILDS;

    /// The end of build 1.0.2.1's code and the start of its data, as
    /// offsets from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// See [`CODE_END`].
    const DATA_START: usize = 0x67E_2000;

    /// Every known build has its functions, and an unknown hash none.
    #[test]
    fn every_known_build_has_hooks() {
        for build in KNOWN_BUILDS {
            assert!(hooks(build.blake3).is_some());
            assert!(hooks(&build.blake3.to_uppercase()).is_some());
        }
        assert!(hooks("00").is_none());
    }

    /// Every function lies in the code with a start a jump fits in, its
    /// moved displacements inside it; the globals lie in the data.
    #[test]
    fn functions_and_globals_lie_where_they_belong() {
        let pager = &HOOKS_1_0_2_1.stream_pager;
        for (_, function) in pager
            .functions()
            .into_iter()
            .chain([("write-back", pager.write_back), ("charge", pager.charge)])
            .chain(HOOKS_1_0_2_1.pager_releases.functions())
            .chain(HOOKS_1_0_2_1.slot_free.functions())
            .chain(HOOKS_1_0_2_1.video_planes.functions())
            .chain(HOOKS_1_0_2_1.script_calls.functions())
        {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert!(
                function
                    .moved
                    .iter()
                    .all(|&at| at + 4 <= function.start.len())
            );
        }
        let calls = pager.read_back_calls;
        let called = [
            calls.substitute,
            calls.blocks,
            calls.bits,
            calls.layout,
            calls.set_layout,
            calls.copy_wanted,
            calls.new16,
            calls.plain_size,
            pager.take_lock,
            pager.give_lock,
        ];
        assert!(called.iter().all(|&offset| offset < CODE_END));
        let globals = [
            pager.lock,
            pager.used,
            pager.budget,
            pager.starved,
            pager.peak,
            pager.categories,
            pager.reserved,
            pager.reserved_size,
            pager.window_a,
            pager.window_size,
            pager.window_b,
        ];
        assert!(globals.iter().all(|&offset| offset >= DATA_START));
    }

    /// The heap's functions lie in the code with a start a jump fits in,
    /// their moved displacements inside it, and its globals in the data;
    /// its check names the first function whose start differs.
    #[test]
    fn the_heaps_functions_and_globals_lie_where_they_belong() {
        let heap = &HOOKS_1_0_2_1.heap_events;
        for (_, function) in heap.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert!(
                function
                    .moved
                    .iter()
                    .all(|&at| at + 4 <= function.start.len())
            );
        }
        assert!(heap.globals().iter().all(|&offset| offset >= DATA_START));
        let base = 0x1_4000_0000;
        assert_eq!(heap.verify(base, |_, _| true), None);
        let kick = base + heap.kick.offset;
        assert_eq!(
            heap.verify(base, |address, _| address != kick),
            Some(heap.kick.offset)
        );
    }

    /// The write-combined heap's functions lie in the code with a start a
    /// jump fits in, and its check names the first whose start differs.
    #[test]
    fn the_write_combined_functions_lie_in_the_code() {
        let writes = &HOOKS_1_0_2_1.write_combined;
        for (_, function) in writes.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        let base = 0x1_4000_0000;
        assert_eq!(writes.verify(base, |_, _| true), None);
        let release = base + writes.release.offset;
        assert_eq!(
            writes.verify(base, |address, _| address != release),
            Some(writes.release.offset)
        );
    }

    /// The settings manager's functions lie in the code with starts a jump
    /// fits in, its gates in the data and its ray tracing fields inside a
    /// block; its check names a differing function.
    #[test]
    fn the_settings_managers_entries_lie_where_they_belong() {
        let settings = &HOOKS_1_0_2_1.settings;
        for (_, function) in settings.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
        }
        let gates = settings.gates;
        assert!(
            [gates.probes, gates.probe_word, gates.state]
                .iter()
                .all(|&at| at >= DATA_START)
        );
        assert!(
            settings
                .fields
                .all()
                .iter()
                .all(|&(at, width)| at + width <= super::BLOCK_SIZE)
        );
        let base = 0x1_4000_0000;
        assert_eq!(settings.verify(base, |_, _| true), None);
        let apply = base + settings.apply.offset;
        assert_eq!(
            settings.verify(base, |address, _| address != apply),
            Some(settings.apply.offset)
        );
    }

    /// The settings manager's way to take a change while the game runs: its
    /// set and every use of the offsets lie in the code, the current, the
    /// pending and the restart block lie one after another, a whole block
    /// each, before the flags, the set's slot is a vtable's, and the check
    /// names the first part that differs.
    #[test]
    fn the_live_settings_path_lies_where_it_belongs() {
        let settings = &HOOKS_1_0_2_1.settings;
        let live = settings.live;
        assert!(live.set.offset < CODE_END && live.set.moved.is_empty());
        assert!(
            live.uses
                .iter()
                .all(|&(at, bytes)| at < CODE_END && !bytes.is_empty())
        );
        assert_eq!(settings.current + super::BLOCK_SIZE, live.pending);
        assert_eq!(live.pending + super::BLOCK_SIZE, live.restart);
        assert!(live.restart + super::BLOCK_SIZE <= live.pending_flag);
        assert!(live.pending_flag < live.restart_flag);
        assert_eq!(live.slot % 8, 0);
        let base = 0x1_4000_0000;
        assert_eq!(live.verify(base, |_, _| true), None);
        assert_eq!(live.verify(base, |_, _| false), Some(live.set.offset));
        let last = live.uses[live.uses.len() - 1].0;
        assert_eq!(
            live.verify(base, |address, _| address != base + last),
            Some(last)
        );
    }

    /// The constant uploads' alignments lie in the code, one apart from
    /// another by more than an instruction, the patched instruction as long
    /// as the old, and the check names the first that differs.
    #[test]
    fn the_constant_uploads_lie_in_the_code() {
        let uploads = HOOKS_1_0_2_1.constant_uploads;
        assert_eq!(uploads.sites.len(), 6);
        for (index, &site) in uploads.sites.iter().enumerate() {
            assert!(site < CODE_END);
            for &other in &uploads.sites[index + 1..] {
                assert!(site.abs_diff(other) >= super::ALIGN_16.len());
            }
        }
        assert_eq!(super::ALIGN_16.len(), super::ALIGN_256.len());
        let base = 0x1_4000_0000;
        assert_eq!(uploads.verify(base, &super::ALIGN_16, |_, _| true), None);
        let third = uploads.sites[2];
        assert_eq!(
            uploads.verify(base, &super::ALIGN_16, |address, _| address != base + third),
            Some(third)
        );
    }

    /// The vertex copies' fills lie in the code apart, with starts a jump
    /// fits in, nothing in them moved, and the check names the first that
    /// differs.
    #[test]
    fn the_vertex_copy_fills_lie_in_the_code() {
        let fills = HOOKS_1_0_2_1.vertex_copy_fills;
        let functions = fills.functions();
        for (index, (_, function)) in functions.iter().enumerate() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
            for (_, other) in &functions[index + 1..] {
                assert_ne!(function.offset, other.offset);
            }
        }
        assert!(fills.copy_at.is_multiple_of(8) && fills.buffer_at.is_multiple_of(8));
        let base = 0x1_4000_0000;
        assert_eq!(fills.verify(base, |_, _| true), None);
        let last = base + fills.fills[2].offset;
        assert_eq!(
            fills.verify(base, |address, _| address != last),
            Some(fills.fills[2].offset)
        );
    }

    /// The descriptor table fills lie in the code with starts a jump fits
    /// in, nothing in them moved, a layout's fields inside its head before
    /// its entries, and the check names the first fill that differs.
    #[test]
    fn the_table_fills_lie_in_the_code() {
        let fills = HOOKS_1_0_2_1.table_fills;
        for (_, function) in fills.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        let layout = fills.layout;
        assert!(layout.count_at + 2 <= layout.resources_at);
        assert!(layout.resources_at < layout.unordered_at);
        assert!(layout.unordered_at < layout.constants_at);
        assert!(layout.constants_at < layout.entries_at);
        assert!(layout.slot_shift + 10 <= 32);
        let base = 0x1_4000_0000;
        assert_eq!(fills.verify(base, |_, _| true), None);
        let compute = base + fills.compute.offset;
        assert_eq!(
            fills.verify(base, |address, _| address != compute),
            Some(fills.compute.offset)
        );
    }

    /// The copies back's functions lie in the code with starts a jump fits
    /// in, their moved displacements inside them, nothing moved in the
    /// read-back item's two, which run on to the game's own; the call site
    /// and the functions they call in the code, their globals in the data,
    /// and the context's list past what its beginning takes; the check
    /// names the first function that differs, an item function when only
    /// it does, and the call site when only it does.
    #[test]
    fn the_copies_back_lie_where_they_belong() {
        let back = HOOKS_1_0_2_1.copy_back;
        for (_, function) in back.functions().into_iter().chain(back.items()) {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert!(
                function
                    .moved
                    .iter()
                    .all(|&at| at + 4 <= function.start.len())
            );
        }
        for (_, function) in back.items() {
            assert_eq!(function.moved, &[] as &[usize]);
        }
        let calls = back.calls;
        assert!(
            [
                calls.bits,
                calls.thread_id,
                calls.target_create,
                calls.square_target_create,
                calls.item_buffer,
                calls.list_begin,
                back.query_read.offset,
            ]
            .into_iter()
            .chain(calls.view_fills)
            .all(|offset| offset < CODE_END)
        );
        assert_eq!(back.query_read.bytes[0], 0xE8);
        let globals = back.globals;
        assert!(
            [
                globals.region_layout,
                globals.query_sampler,
                globals.query_scale,
                globals.thread_index,
            ]
            .into_iter()
            .chain(globals.views)
            .all(|offset| offset >= DATA_START)
        );
        assert!(globals.list_begin_at < globals.list_at);
        let base = 0x1_4000_0000;
        assert_eq!(back.verify(base, |_, _| true), None);
        let first = back.functions()[0].1.offset;
        assert_eq!(back.verify(base, |_, _| false), Some(first));
        let freeing = base + back.item_free.offset;
        assert_eq!(
            back.verify(base, |address, _| address != freeing),
            Some(back.item_free.offset)
        );
        let site = base + back.query_read.offset;
        assert_eq!(
            back.verify(base, |address, _| address != site),
            Some(back.query_read.offset)
        );
    }

    /// The render phases' making lies in the code with a start a jump fits
    /// in, nothing in it moved, and its check names it when its start
    /// differs.
    #[test]
    fn the_render_phases_making_lies_in_the_code() {
        let phases = &HOOKS_1_0_2_1.render_phases;
        for (_, function) in phases.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        let base = 0x1_4000_0000;
        assert_eq!(phases.verify(base, |_, _| true), None);
        assert_eq!(phases.verify(base, |_, _| false), Some(phases.make.offset));
    }

    /// The game's settings Ravana offers never touch a byte of the ray
    /// tracing fields, which ray tracing's own modes set.
    #[test]
    fn the_offered_settings_leave_the_ray_tracing_fields_alone() {
        let settings = &HOOKS_1_0_2_1.settings;
        for offered in settings.offered {
            let span = offered.at..offered.at + offered.storage.width();
            for (at, width) in settings.fields.all() {
                assert!(
                    span.end <= at || at + width <= span.start,
                    "{} meets the ray tracing field at {at:#x}",
                    offered.key
                );
            }
        }
    }

    /// The structure memory's two functions lie in the code with a start a
    /// jump fits in, nothing in it moved, and its check names the first
    /// whose start differs.
    #[test]
    fn the_structure_memory_functions_lie_in_the_code() {
        let memory = &HOOKS_1_0_2_1.structure_memory;
        for (_, function) in memory.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        let base = 0x1_4000_0000;
        assert_eq!(memory.verify(base, |_, _| true), None);
        let given_back = base + memory.given_back.offset;
        assert_eq!(
            memory.verify(base, |address, _| address != given_back),
            Some(memory.given_back.offset)
        );
    }

    /// The arena's pointer lies in the data, its load inside the give-back
    /// function, whose displacement reaches the pointer; another pointer or
    /// other bytes fail the check.
    #[test]
    fn the_structure_arena_is_loaded_where_it_lies() {
        let memory = &HOOKS_1_0_2_1.structure_memory;
        let arena = memory.arena;
        assert!(arena.pointer >= DATA_START);
        let (load, bytes) = arena.load;
        assert!(load > memory.given_back.offset && load < memory.given_back.offset + 0x40);
        assert_eq!(bytes.len(), 7);
        let base = 0x1_4000_0000;
        assert!(arena.verify(base, |_, _| true));
        assert!(!arena.verify(base, |_, _| false));
        let elsewhere = super::StructureArena {
            pointer: arena.pointer + 8,
            ..arena
        };
        assert!(!elsewhere.verify(base, |_, _| true));
    }

    /// The loaded textures' functions and call sites lie in the code with
    /// starts a jump fits in, the functions their replacements call too,
    /// their table of methods and view parameters in the read-only data,
    /// their other globals in the data, and their check names a differing
    /// one.
    #[test]
    fn the_loaded_textures_entries_lie_where_they_belong() {
        let loaded = &HOOKS_1_0_2_1.loaded_textures;
        assert!(
            loaded
                .functions()
                .iter()
                .all(|(_, function)| function.offset < CODE_END && function.start.len() >= 5)
        );
        assert!(loaded.called().iter().all(|&at| at < CODE_END));
        let g = &loaded.globals;
        assert!(
            [g.vtable, g.view_params]
                .iter()
                .all(|&at| (CODE_END..DATA_START).contains(&at))
        );
        assert!(
            [g.layouts, g.default_view]
                .iter()
                .chain(&g.views)
                .chain(&g.textures)
                .all(|&at| at >= DATA_START)
        );
        let base = 0x1_4000_0000;
        assert_eq!(loaded.verify(base, |_, _| true), None);
        let rows = base + loaded.rows.offset;
        assert_eq!(
            loaded.verify(base, |at, _| at != rows),
            Some(loaded.rows.offset)
        );
    }

    /// The mip streaming's functions lie in the code with starts a jump fits
    /// in, the address getter and the functions the card levels call too,
    /// its globals in the data, a job's counts as aligned words within the
    /// bytes its eligibility check reads, and its check names a differing
    /// function, the address getter among them.
    #[test]
    fn the_mip_streaming_entries_lie_where_they_belong() {
        let levels = &HOOKS_1_0_2_1.mip_levels;
        for (_, function) in levels.functions() {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
        }
        assert!(
            [levels.pressure, levels.slots, levels.classes]
                .iter()
                .all(|&at| at >= DATA_START)
        );
        assert!(levels.address.offset < CODE_END);
        assert!(levels.called().iter().all(|&at| at < CODE_END));
        let g = &levels.globals;
        assert!(
            [
                g.classes,
                g.slots,
                g.jobs_pending,
                g.jobs_reading,
                g.jobs_reading_tail,
                g.tracked,
                g.files,
                g.readback,
                g.thread_index
            ]
            .iter()
            .all(|&at| at >= DATA_START)
        );
        assert_eq!((g.classes, g.slots), (levels.classes, levels.slots));
        let job = levels.job;
        assert!(
            [job.entries, job.pages, job.fresh]
                .iter()
                .all(|&at| at % 4 == 0 && at + 4 <= job.bytes)
        );
        let base = 0x1_4000_0000;
        assert_eq!(levels.verify(base, |_, _| true), None);
        let address = base + levels.address.offset;
        assert_eq!(
            levels.verify(base, |at, _| at != address),
            Some(levels.address.offset)
        );
        let swap = base + levels.swap_in.offset;
        assert_eq!(
            levels.verify(base, |address, _| address != swap),
            Some(levels.swap_in.offset)
        );
    }

    /// The band choice of streamed textures lies in the code apart from the
    /// mip streaming's other functions, with a start a jump fits in and
    /// nothing in it moved, as it is replaced whole.
    #[test]
    fn the_band_choice_lies_in_the_code() {
        let levels = &HOOKS_1_0_2_1.mip_levels;
        let band = levels.band;
        assert!(band.offset < CODE_END);
        assert!((5..=19).contains(&band.start.len()));
        assert_eq!(band.moved, &[] as &[usize]);
        assert!(
            levels
                .functions()
                .iter()
                .all(|(_, function)| function.offset != band.offset)
        );
        assert_ne!(levels.address.offset, band.offset);
    }

    /// The check names the first function whose start differs, and none
    /// when all hold.
    #[test]
    fn the_check_names_a_differing_function() {
        let pager = &HOOKS_1_0_2_1.stream_pager;
        let base = 0x1_4000_0000;
        assert_eq!(pager.verify(base, |_, _| true), None);
        let unmap = base + pager.unmap.offset;
        let found = pager.verify(base, |address, _| address != unmap);
        assert_eq!(found, Some(pager.unmap.offset));
    }

    /// The functions the game waits in lie in the code, each its own, with
    /// starts a jump fits in and nothing in them moved; the check names
    /// the first whose start differs.
    #[test]
    fn the_waits_lie_in_the_code() {
        let waits = &HOOKS_1_0_2_1.waits;
        let functions = waits.functions();
        for (_, function) in functions {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert_eq!(function.moved, &[] as &[usize]);
        }
        let mut offsets: Vec<usize> = functions.iter().map(|(_, f)| f.offset).collect();
        offsets.sort_unstable();
        offsets.dedup();
        assert_eq!(offsets.len(), functions.len());
        let base = 0x1_4000_0000;
        assert_eq!(waits.verify(base, |_, _| true), None);
        let card = base + waits.card_wait.offset;
        assert_eq!(
            waits.verify(base, |address, _| address != card),
            Some(waits.card_wait.offset)
        );
    }
}
