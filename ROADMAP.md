# Roadmap

The target is to replace both Windows Explorer and WizTree for daily use.

## Browsing

- [x] Three-column view with keyboard navigation (arrows and `h j k l`)
- [x] Tabs
- [x] Filter-as-you-type, hidden files toggle
- [x] Editable path with a breadcrumb
- [x] Drives and bookmarks
- [x] Back and forward history
- [ ] Second pane
- [ ] Sort by size, date or type
- [ ] Copy, move, rename, new folder, with undo
- [ ] Bulk rename
- [ ] User bookmarks and recent folders
- [ ] Jump to any folder by typing part of its name
- [ ] Instant search by name across a whole drive (from the file table index)
- [ ] Windows shell context menu and drag and drop
- [ ] Archives opened as folders (zip, 7z, tar)
- [ ] Editable key bindings

## Preview

- [x] Images (png, jpeg, gif, webp, bmp, tiff, ico, svg)
- [x] Text and code
- [x] Folder summary: contents, size, split by file type, largest children
- [ ] Syntax highlighting
- [ ] More image formats (avif, heic, raw)
- [ ] Audio with waveform and tags
- [ ] Video with scrubbing
- [ ] PDF
- [ ] Hex view for anything else

## Disk usage

Everything WizTree does:

- [ ] Whole-drive scan from the NTFS master file table (seconds, needs administrator)
- [x] Folder-by-folder scan on every core, for any drive or folder
- [x] Treemap, coloured by file type
- [x] Tree sorted by size, with percentage of parent and file counts
- [x] Breakdown by file extension
- [x] Largest files list
- [x] Free space shown in the map
- [x] Folder sizes in the browse columns after a scan
- [ ] Size on disk next to logical size; hard links counted once
- [ ] Zoom the treemap into a folder
- [ ] Live results while a scan is running
- [ ] Export to CSV
- [ ] Save and reopen a scan

And what it does not:

- [ ] Live updates from the change journal, so a scan never goes stale
- [ ] Compare two scans to see what grew
- [ ] Duplicate finder

## Clearing out

- [x] Mark files from any view into one deletion list
- [x] Running total of space to be freed
- [x] Recycle Bin or permanent delete, with a confirmation that names the amount
- [x] Totals and views update after deleting, without a rescan
- [ ] Warnings for system and in-use files

## Distribution

- [x] Nightly and stable releases from CI, x64 and arm64
- [ ] Installer and winget package
- [ ] Update check inside the app
- [ ] Signed binaries
