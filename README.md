# `tdf`

A terminal-based PDF viewer.

Designed to be performant, very responsive, and work well with even very large PDFs. Built with [`ratatui`](https://github.com/ratatui-org/ratatui).

![What it looks like](./example_scrt.png)

## About this fork

This is a personal fork of [itsjunetime/tdf](https://github.com/itsjunetime/tdf) which reworks navigation. The changes were written with the help of AI, which upstream doesn't accept, so please don't send them there.

What's different:
- Continuous scrolling through the whole document, with a switch back to paged mode
- Pages are re-rendered when zooming, so text stays sharp instead of being stretched (extremely high zoom levels are still slightly blurry)
- Table of contents, with filtering
- The horizontal position can be locked
- The place, zoom and mode are remembered for each document, in `$XDG_STATE_HOME/tdf` (`~/.local/state/tdf` by default). They're tied to the file's path, so moving the file forgets them
- Repeat counts (`5j`), half/full screen scrolling, and going back after a jump
- Key presses are no longer lost while images are being sent to the terminal
- Less memory used when zoomed in

Zooming and continuous scrolling need a terminal which supports the [kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/).

### Keys

| Key | Action |
| --- | --- |
| `j` / `k`, down / up | Start of the next / previous page |
| wheel, trackpad, `J` / `K` | Scroll |
| `ctrl+d` / `ctrl+u` | Scroll half a screen |
| `ctrl+f` / `ctrl+b`, space | Scroll a whole screen |
| `ctrl+e` / `ctrl+y` | Scroll a single line |
| `gg` / `G` | Start / end (of the page if paged and zoomed in) |
| `42G`, `42g`, `g42` + enter | Go to page 42 |
| `t` | Table of contents (`j` / `k` to move, `/` to filter, enter to go) |
| `ctrl+o` / `ctrl+i` | Back / forward through jumps |
| `s` | Switch between continuous scrolling and pages |
| `z` | Switch between whole page and zoomed in |
| `o` / `O`, `+` / `-`, ctrl+wheel | Zoom in / out |
| `=` | Fit page to the width of the screen |
| `x` | Lock the horizontal position |
| `h` / `l`, left / right | Pan if the page is too wide, otherwise flip pages |
| `H` / `L`, `0` / `$` | Pan by a lot, pan to the left / right edge |
| `/`, `n` / `N` | Search, next / previous page with results |
| `i`, `r`, `f` | Invert colors, rotate, fullscreen |
| `?`, `q`, `ctrl+z` | Help, quit, suspend |

## Features:
- Asynchronous Rendering
- Searching
- Hot reloading
- Responsive details about rendering/search progress
- Reactive layout

## Installation

1. Get the rust toolchain from [rustup.rs](https://rustup.rs)
2. Run `cargo install --git https://github.com/KrokaKrola/tdf.git --branch scroll-view`

If you want to use this with `epub`s or `cbz`s, add `--features epub` or `--features cbz` to the command line (or `--features cbz,epub` for both)

## To Build
First, you need to install the system dependencies. This will generally only include `libfontconfig` and `clang`. If you're on linux, these will probably show up in your package manager as something like `libfontconfig1-devel` or `libfontconfig-dev` and just `clang`.

If it turns out that you're missing one of these, it will fail to compile and tell you what library you're missing. Find the development package for that library in your package manager, install it, and try to build again. Now, the important steps:

1. Get the rust toolchain from [rustup.rs](https://rustup.rs)
2. Clone the repo and `cd` into it
3. Run `cargo build --release`

The binary should then be found at `./target/release/tdf`.

You can also pull this in via [radicle](https://radicle.xyz) with `rad clone rad:zb11K1XGfQooopqEfwtCMyvbcyK1`

## Why in the world would you use this?

I dunno. Just for fun, mostly.

## Can I contribute?

Yeah, sure. Please do.

Please note, though, that:
1. No AI-generated or AI-assisted or AI-viewed or AI-anythinged code will be accepted. "AI" is a plague upon this earth and I won't be caught dead pretending it's normal.
2. All contributions will be treated as licensed under MPL-2.0 :)
