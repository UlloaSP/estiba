# Estiba

A file explorer for Windows, written in Rust with [GPUI](https://www.gpui.rs/).

*Estiba* is the Spanish word for stowage: the craft of packing a ship's hold so
that everything fits and nothing shifts. That is the job here — move through
your files quickly, see what is taking up the space, and clear it out.

## What it does

**Browse like ranger.** Three columns: where you came from, where you are, and
what is under the cursor. Everything is reachable from the keyboard, and the
mouse works everywhere too.

**See files without opening them.** Images, video, audio, text, code and PDFs
preview in the third column. No separate viewer, no waiting for another app.

**Find what fills the disk.** Estiba reads the NTFS master file table directly,
so a whole drive is measured in seconds instead of minutes. The result is a
treemap, a size-sorted tree, a breakdown by file type and a list of the largest
files.

**Clear it out safely.** Mark files from any view, review the list with the
total you will get back, then send them to the Recycle Bin or delete them for
good.

## Status

Early. See [ROADMAP.md](ROADMAP.md) for what works today and what is next.

## Build

Requires the Rust stable toolchain and the MSVC build tools.

```
cargo run --release
```

Reading the master file table needs administrator rights. Without them Estiba
falls back to a regular folder scan, which is slower but gives the same result.

## Licence

MIT
