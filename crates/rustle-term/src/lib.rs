#![forbid(unsafe_code)]

mod blocks;
mod codec;
mod file_link;
mod frozen;
mod input;
mod links;
mod markers;
mod owner;
mod palette;
mod reflow;
mod shared;
mod snapshot;
mod swift;
mod terminal;
mod utf8;
mod wrap;

pub use blocks::{Block, BlockId, BlockInfo, BlockKind, CmdEffects, Phase, Shed};
pub use codec::{CodecError, decode_block, encode_block};
pub use file_link::{LinkTarget, is_local, link_target, starts_program};
pub use frozen::{FrozenLine, FrozenLink};
pub use input::{
    Key, Modifiers, MouseAction, MouseButton, MouseEvent, MouseModes, NamedKey,
    encode_alternate_scroll, encode_mouse,
};
pub use links::LinkKind;
pub use owner::ScreenOwner;
pub use palette::Palette;
pub use shared::{OutputFeed, SharedTerminal};
pub use snapshot::{
    BackgroundRun, CursorShape, CursorSnapshot, Row, SelectionSpan, Snapshot, TextRun,
    UnderlineStyle,
};
pub use terminal::{
    GridSize, Link, LiveExtent, LiveLink, Modes, ScrollTarget, SelectionKind, Side, Terminal,
    TerminalEvent, ViewportPoint,
};
