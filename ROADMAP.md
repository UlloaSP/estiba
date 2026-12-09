# Roadmap

The target is to replace both Windows Explorer and WizTree for daily use.

## Browsing

- [ ] Three-column view with keyboard navigation (arrows and `h j k l`)
- [ ] Tabs and a second pane
- [ ] Sort, filter-as-you-type, hidden and system files toggle
- [ ] Copy, move, rename, new folder, with undo
- [ ] Bulk rename
- [ ] Bookmarks and recent folders
- [ ] Jump to any folder by typing part of its name
- [ ] Instant search by name across a whole drive (from the file table index)
- [ ] Windows shell context menu and drag and drop
- [ ] Archives opened as folders (zip, 7z, tar)

## Preview

- [ ] Images (png, jpeg, gif, webp, bmp, svg, avif, heic)
- [ ] Text and code with syntax highlighting
- [ ] Audio with waveform and tags
- [ ] Video with scrubbing
- [ ] PDF
- [ ] Folder summary: item count, size, largest children
- [ ] Hex view for anything else

## Disk usage

Everything WizTree does:

- [ ] Whole-drive scan from the NTFS master file table
- [ ] Folder scan fallback for non-NTFS and network drives, and when not elevated
- [ ] Treemap, coloured by file type
- [ ] Tree sorted by size, with percentage of parent, item counts and dates
- [ ] Size on disk next to logical size; hard links counted once
- [ ] Breakdown by file extension
- [ ] Largest files list
- [ ] Free space and reserved space shown in the map
- [ ] Export to CSV
- [ ] Save and reopen a scan

And what it does not:

- [ ] Live updates from the change journal, so a scan never goes stale
- [ ] Compare two scans to see what grew
- [ ] Duplicate finder

## Clearing out

- [ ] Mark files from any view into one deletion list
- [ ] Running total of space to be freed
- [ ] Recycle Bin or permanent delete
- [ ] Warnings for system and in-use files
