# Roadmap

The target is to replace both Windows Explorer and WizTree for daily use.

## Browsing

- [x] Three-column view with keyboard navigation (arrows and `h j k l`)
- [x] Tabs
- [x] Filter-as-you-type, hidden files toggle
- [x] Editable path with a breadcrumb
- [x] Drives and bookmarks
- [x] Back and forward history
- [x] Second pane
- [x] Sort by name, size, date or type
- [x] Details view with date, type and size columns; thumbnail grid for photo folders
- [x] Folders refresh by themselves when their contents change
- [x] Select a range with `Shift`, toggle with `Ctrl`, drag a box, select all, invert
- [x] Copy, move, rename, new folder, with undo
- [x] Copy and paste to and from Windows Explorer and other apps
- [x] Progress and cancel for long copies and moves
- [x] A queue for copies and moves: several at once, pause, a choice on a name clash
- [x] Bulk rename
- [x] User bookmarks and recent folders
- [x] Pin a file, or the folder under the cursor, to the rail
- [x] Jump to any folder by typing part of its name
- [x] Command palette: every action by name
- [x] Search inside a folder and its subfolders, by name and by content
- [x] Flat view: every file under a folder in one list
- [x] Instant search by name across a whole drive (from the file table index)
- [x] Windows shell context menu and drag and drop
- [x] Archives opened as folders (zip, 7z, tar)
- [x] Compress to zip and extract here
- [x] Recycle Bin as a folder, with restore
- [x] Network shares, WSL and long paths
- [x] Cloud placeholders (OneDrive) shown as such and never downloaded by a preview or a scan
- [x] The folders of OneDrive, Dropbox, iCloud Drive and the like in the rail
- [ ] Google Drive and OneDrive opened straight from their accounts, with no program of theirs installed: sign in from Estiba, then browse, preview, copy and delete there. It needs an app registered with Google and with Microsoft, and Google asks for a verification before more than a hundred people can use one that reads a whole Drive
- [x] Properties, open with, copy path, open a terminal here
- [x] Folder sizes measured in the background, without a scan
- [x] Compare two folders and sync one to the other
- [x] Git status next to files in a repository
- [x] Tags
- [ ] Colour labels
- [x] Editable key bindings

## Preview

- [x] Images (png, jpeg, gif, webp, bmp, tiff, ico, svg)
- [x] Text and code
- [x] Folder summary: contents, size, split by file type, largest children
- [x] Syntax highlighting
- [x] More image formats (avif, heic, raw), read by the codecs Windows has from the Store
- [x] Audio with waveform and tags
- [x] Video with scrubbing
- [x] PDF
- [x] Hex view for anything else
- [x] Full-window viewer: zoom, rotate, next and previous, slideshow
- [x] Opening a file shows it in Estiba, with the whole window, and not in another program
- [x] Photo details (camera, date, place) and media details (codec, bitrate, length)
- [x] Fonts, Markdown and HTML as pages, Office and OpenDocument files (docx and odt as the pages they print on, xlsx and ods as sheets, pptx and odp as slides, the older formats as their text)
- [x] Archive contents
- [x] Checksums (SHA-256, MD5) on request

## Disk usage

Everything WizTree does:

- [x] Whole-drive scan from the NTFS master file table (seconds, needs administrator)
- [x] Folder-by-folder scan on every core, for any drive or folder
- [x] Treemap, coloured by file type
- [x] Tree sorted by size, with percentage of parent and file counts
- [x] Breakdown by file extension
- [x] Largest files list
- [x] Free space shown in the map
- [x] Folder sizes in the browse columns after a scan
- [x] Size on disk next to logical size; hard links counted once
- [x] Zoom the treemap into a folder
- [x] Live results while a scan is running
- [x] Export to CSV, in the columns WizTree uses
- [x] Save and reopen a scan
- [x] Filter the scan by name, extension, size or age, and see the map follow
- [x] Click a file type to see only its files
- [x] Files by age: what has not been touched in years
- [x] Every file in one list sorted by size, not only the largest few
- [x] Scan several drives into one map
- [x] Treemap saved as an image

And what it does not:

- [x] Live updates as files change, so a scan does not go stale
- [x] Compare two scans to see what grew
- [x] Duplicate finder

## Clearing out

- [x] Mark files from any view into one deletion list
- [x] Running total of space to be freed
- [x] Recycle Bin or permanent delete, with a confirmation that names the amount
- [x] Totals and views update after deleting, without a rescan
- [x] Warnings for system and in-use files
- [x] Suggestions: temp files, caches, old downloads, empty folders, installers already installed
- [x] Developer leftovers found by name: `node_modules`, `target`, `.venv`, package caches
- [x] What Windows itself is holding: hibernation file, page file, update leftovers, restore points
- [x] A log of what was deleted and how much it freed

## The app itself

- [x] Settings: start folder, what `Space` and `Enter` do
- [x] Settings: theme
- [x] Settings: text size
- [x] Reopen the tabs from last time
- [x] One running copy: opening a folder from elsewhere adds a tab
- [x] Become the default file manager (`Win+E`, "Open folder" from other apps), and "Open in Estiba" in Explorer's menu
- [x] Ask for administrator rights only for the action that needs them
- [x] Light theme and high contrast
- [x] Spanish, and a way to add other languages

## Distribution

- [x] Nightly and stable releases from CI, x64 and arm64
- [x] Installer
- [ ] winget package: the manifest is written with each stable release, and has still to be sent
- [x] Updates inside the app: found, downloaded and checked in the background, installed with one restart; stable or nightly
- [ ] Signed binaries
