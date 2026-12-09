<img src="assets/logo/estiba.svg" width="88" alt="">

# Estiba

A file explorer for Windows, written in Rust with [GPUI](https://www.gpui.rs/).

*Estiba* is the Spanish word for stowage: the craft of packing a ship's hold so
that everything fits and nothing shifts. That is the job here. Move through
your files quickly, see what is taking up the space, and clear it out.

![Disk usage: a size-sorted tree, a treemap coloured by file type, file types and largest files](docs/disk-usage.png)

## What it does today

**Browse like ranger.** Three columns: the folder you came from, the folder you
are in, and a preview of whatever is under the cursor. Arrows or `h j k l`
move, the mouse works everywhere, and there are tabs.

**Preview without opening.** Images and text or code show in the third column.
Folders show what is inside. Other files show their details and open in their
usual app.

**Find what fills the disk.** Scan a drive or a folder and get a treemap
coloured by file type, a tree sorted by size, a breakdown by extension and the
largest files. After a scan, folder sizes also show while you browse.

**Clear it out safely.** Press `M` on anything, in any view, to put it on the
deletion list. The list shows how much space you get back before you commit.
Then move it all to the Recycle Bin, or delete it for good after a
confirmation that names the amount.

It is early. Video, audio and PDF previews, reading the NTFS file table for
scans that take seconds, and copy, move and rename are not there yet.
[ROADMAP.md](ROADMAP.md) has the full list.

## Keys

| Keys | What they do |
|---|---|
| `↓` `↑` or `j` `k` | Move the cursor |
| `→` `l` `Enter` | Open the folder or file |
| `←` `h` `Backspace` | Go to the parent folder |
| `Home` `End` or `g` `G` | First, last |
| `Space` | Select |
| `M` | Mark or unmark for deletion |
| `Delete` | Move to the Recycle Bin |
| `Shift+Delete` | Delete permanently, after confirming |
| `/` | Filter the folder as you type |
| `Ctrl+L` | Type a path |
| `Ctrl+H` | Show or hide hidden files |
| `Ctrl+1` `Ctrl+2` `Ctrl+3` | Browse, disk usage, deletion list |
| `Ctrl+T` `Ctrl+W` `Ctrl+Tab` | New tab, close tab, next tab |
| `Alt+←` `Alt+→` | Back, forward |
| `F5` | Refresh, or rescan in disk usage |

## Install

Download a build from [Releases](https://github.com/UlloaSP/estiba/releases),
unzip it and run `estiba.exe`. There are two kinds:

- **Stable** releases are tagged `vX.Y.Z`.
- **Nightly** builds are cut from `main` whenever it has changed, at most every
  six hours. They are marked as pre-releases.

## Build

Requires the MSVC build tools. The Rust toolchain is pinned in
`rust-toolchain.toml` and rustup installs it on first build.

```
cargo run --release
```

`cargo run --release -- D:\Photos` opens that folder.

## Design

The interface follows [design/DESIGN.md](design/DESIGN.md), with a mockup next
to it. Colour belongs to the files: each file type has one colour, used for its
icon, its size bar and its treemap tile. Everything else stays neutral.

## Licence

MIT. Bundled fonts (Atkinson Hyperlegible Next and Mono) are under the SIL Open
Font License; icons are from Lucide under the ISC licence.
