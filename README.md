<p align="center">
  <img src="./assets/logo/estiba.svg" width="80" height="80" alt="Estiba logo" />
</p>

<h1 align="center">Estiba</h1>

<p align="center">A file explorer for Windows that also shows you what fills the disk.</p>

<p align="center">
  <a href="https://github.com/UlloaSP/estiba/releases"><strong>Download</strong></a> ·
  <a href="./ROADMAP.md">Roadmap</a> ·
  <a href="./design/DESIGN.md">Design</a> ·
  <a href="./CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <img src="./docs/disk-usage.png" width="100%" alt="Estiba's disk usage view: a tree sorted by size, a treemap coloured by file type, the space each file type takes, and the largest files" />
</p>

Estiba lets you move through your folders from the keyboard, see a file without opening it, and find out where the space went. When you know what you no longer need, you delete it from the same window.

It is written in Rust with [GPUI](https://www.gpui.rs/). _Estiba_ is the Spanish word for stowage: packing a ship's hold so that everything fits and nothing shifts.

## What you get

- **Three columns, like ranger.** The folder you came from, the folder you are in, and a preview of whatever is under the cursor. Arrows or `h j k l` move. The mouse works everywhere too. When another program adds, changes or removes a file, the folder shows it by itself.
- **Opening a file shows it in Estiba.** `Enter` or a double click on a picture, music, a video, a PDF, a document or a text file gives it the whole window, in Estiba's own viewer and player, and music and video start to play. No other program opens. `Esc` goes back to the lists. `O` hands the file to the program Windows opens it with, and the settings can make `Enter` do that.
- **Previews.** Images and text show next to the list, and code comes in colour. What a file shows has the room: under its name one line says what it is, and `I`, or the button beside the name, lists everything known of it below. `F` gives any preview the whole view, with the lists away, and `F` or `Esc` brings them back. A long text is read as you go down it, not all at once. A long line of text goes on below, or `W` leaves it on one line that you reach sideways. `C` goes between a Markdown or HTML page and the text it is written as. A click on something in the preview of a folder or of an archive takes you to it. Photos from a phone (HEIC, AVIF) and raw files from a camera (DNG, NEF, CR2, ARW and more) show too, through codecs from the Microsoft Store that your Windows may or may not have: HEIF Image Extensions with HEVC Video Extensions for HEIC, HEIF Image Extensions with AV1 Video Extension for AVIF, and Raw Image Extension for raw files. Where one is missing, the preview says which. On a picture, `F` gives it the whole window: zoom with the wheel or `+` and `-`, drag it around, turn it, go through the folder's pictures with the arrows, or let a slideshow do it. `M` and `Delete` work there too, so you can clear out a folder of photos without leaving it. A PDF shows its pages one under the other, as wide as the preview: scroll through them, or go a page at a time with `,` and `.`. A Markdown file shows as the page it describes, with its headings, lists, code and tables. So does an HTML file, with the pictures it carries or that lie beside it: nothing is fetched from the network and no script runs. A long page, like a long text, is read as you go down it. A Word document (docx) and an OpenDocument text (odt) show as the pages they print on, laid out as Word lays them out: white sheets of the document's own paper and margins, one under the other, as wide as the preview and no larger than the paper itself, with its fonts, sizes and colours, its numbered lists, its tables and its pictures where they stand, its headers and footers on every page and its footnotes at the foot of theirs. A long one is there at once: its first pages show while the rest are read and laid out as you get near them. `,` and `.` go a screen at a time. A font this computer does not have is drawn in one like it. Text does not go around a picture or in columns, and charts, equations, comments and the marks of tracked changes are left out. An Excel workbook (xlsx) and an OpenDocument spreadsheet (ods) show as they do in Excel: one sheet at a time, white under any theme, with the tabs of the sheets along the bottom and the letters of the columns and the numbers of the rows always in view. Each cell has the number format, the font, the fill, the borders and the alignment the file gives it, the columns and rows their widths and heights, merged cells are one, frozen panes stay where they are, pictures lie where they were put, and the rows, columns and sheets the file hides are left out. A click on a tab, or `,` and `.`, goes to another sheet. The wheel scrolls a sheet, sideways with `Shift`, and so do `Ctrl` and the arrows, however many rows it has. A workbook is read as far as you look: its first rows are there at once whatever its size, a sheet is read when you go to its tab, and the rest as you scroll towards it. Where you jump far ahead, the rows show empty with fainter numbers until they are read. A formula shows the value the file keeps for it. Charts, conditional formatting and comments are left out. A presentation (pptx, odp) shows its slides one under the other, each drawn as it looks: its background, its text in the sizes and colours the file gives it, its bullets, its pictures and its tables where they stand. A long one is there at once, with a sheet for every slide: each is read as you get near it, wherever in the presentation that is. `,` and `.` go a slide at a time. Charts, diagrams, shapes other than boxes, rotation and effects are left out, and nothing is fetched from the network. The older Office files (doc, xls, ppt) and RTF show their text alone, which Windows reads. On a page wider than a line is good to read, the text stays in the middle, and a table too wide for the preview scrolls sideways. A font (ttf, otf, ttc) shows the alphabet and a sentence in a few sizes, drawn from the file without installing it. A photo says which camera took it, when, with what exposure and where. Music and video play there: a waveform or the picture, a track to drag along, and the volume, with the length, the codecs and the bit rate under them. A video shows a frame of itself before it plays. Where Windows has no decoder for its sound, the picture plays without it, and where it has none for the picture, the preview says which codec is missing. A folder shows what is inside it and how its size splits by file type. An archive (zip, 7z, tar) shows what is at the top of it, how many folders and files it holds in all, and how much they take once unpacked; a tar larger than 256 MB is left unread until you open it. Anything else shows its bytes: the offset, the bytes in hex and the same bytes as text, read a little at a time, so a file of many gigabytes opens as fast as a small one. The wheel or `,` and `.` go through them. `#`, or its button beside the name, works out the SHA-256 and the MD5 of the file under the cursor, with a meter while a large one is read. Press it again, or click one, to copy it. A file that OneDrive or another provider keeps in the cloud has a small cloud next to its name, and Estiba never downloads it on its own: it gets no preview, and neither a scan nor the search for duplicates reads it. It comes down when you open or copy it.
- **Disk usage.** Scan a drive or a folder. You get a treemap coloured by file type, a tree sorted by size, the space each extension takes, and every file by size. One scan can cover every drive at once. The tree and the map fill in while the scan runs, so you can start looking around before it is done. A fast scan of an NTFS drive reads its file table instead of opening every folder. Windows asks for administrator rights for that, and only then. Once it is done it keeps up with the disk: what other programs write, grow or delete shows in a second or two, with no new scan. Sizes come with the space taken on disk, and a file with several hard links is counted once. Zoom the map into a folder, or narrow the whole scan to a file type, a name, a size or an age: `type:video >1gb older:2y`. Export the scan to CSV and open it again later, or save the map as a picture. Scan again, or pick a scan you saved, and `C` shows what grew and what shrank since.
- **Details and thumbnails.** `V` turns the folder into a list with the date, the type and the size in columns, then into thumbnails of its photos and videos, then back. Estiba remembers which you chose.
- **Two panes when you want them.** `F3` puts a second folder beside the first, with the preview still there. `Tab` goes from one to the other, and `Ctrl+Shift+C` or `Ctrl+Shift+X` sends what you picked straight across.
- **Pick several at once.** `Space` or `Insert` picks what is under the cursor. `Shift` with the arrows or with a click picks everything from where you started to where you are, and `Ctrl` with a click adds one or takes it out. Drag from beside a name, or from empty space, and a box picks what it touches. `Ctrl+A` picks everything and `Ctrl+I` swaps what is picked for what is not.
- **Copy, move, rename.** `Ctrl+C`, `Ctrl+X`, `Ctrl+V`, `F2`, and a menu on the right button. What you copy or cut here pastes in Explorer and in other programs, and what you copy or cut there pastes here. When a name is taken, Estiba asks before it copies anything: keep both and the new one gets a number, skip it, or replace what is there, which goes to the Recycle Bin. A long copy shows its progress in the status bar, where you can pause it or stop it. Start another one meanwhile and it waits its turn; `Ctrl+J` lists them all. `Ctrl+Z` undoes the last step.
- **Rename many at once.** Select several and press `F2`. Write the new name once, with `#` where a number goes and `*` where the old name stays, or say what text to find and what to put in its place. Every new name shows before any is given, and one that is taken or not allowed stops the whole rename. `Ctrl+Z` gives all the old names back.
- **A deletion list.** Press `M` on anything, in any view. The list adds up how much space you get back before you delete a thing.
- **Suggestions.** After a scan, the deletion list has a second page with what is usually safe to clear: temp files nobody touched for a week, caches, downloads left alone for six months, empty folders, installers of programs you already have, and what developer tools leave behind, such as `node_modules`, `target`, `.venv` and package caches. Each one says why it is there. Nothing is marked until you add it.
- **Duplicates.** The next page finds the files of a scan that have the same content. It compares sizes first, which the scan already knows, and reads only the files that share one. Each group says how much its extra copies take, and the groups that give back most come first. `M` adds a copy to the list and `A` adds all but one. One copy of a group always stays. Files under 64 KB are left out, and two names of one file (a hard link) are not two copies.
- **What Windows is holding.** Another page shows the hibernation file, the page file, the updates Windows downloaded, an earlier Windows and the restore points, with the size of each and how Windows gives the space back. Estiba does not delete these. It opens the setting that does, or copies the command. Windows shows the size of restore points only to an administrator.
- **Drag and drop.** Drag a file by its icon or its name onto Explorer, the desktop or another program, and it goes there as it would from Explorer. Drag one of the files you picked and all of them go. Drop files from any program onto a pane and they are copied into its folder, or moved there with `Shift` held: through the queue of copies, with its question when a name is taken. From one pane to the other is the same. What is dropped on the folder it is already in stays as it is.
- **The menu of Windows.** **Windows menu** in the menu, or `Shift+F10` twice, opens the menu Explorer has for the same files, with everything other programs have put in it: open with, send to, properties, your archiver, your antivirus. Windows draws it and runs what you choose.
- **A log of what you deleted.** The last page of the deletion list keeps every deletion between runs: when, what, how much it took, and whether it went to the Recycle Bin or for good. Undo a deletion and it leaves the log. The log is a file next to your settings, `%APPDATA%\Estiba\deleted.jsonl`.
- **Settings.** `Ctrl+,` or the cog at the top right. Start with the tabs of last time or with one folder of your choice. Let `Enter` hand a file to the program Windows opens it with, instead of showing it in Estiba. Let `Space` look at a file instead of selecting it: a picture fills the window, and music and video play or pause. Choose the theme: dark, light, high contrast, or the one Windows is in. Make the text larger, 115 % or 130 %: the rows, the buttons and the icons grow with it.
- **English and Spanish.** Estiba starts in Spanish when Windows is in Spanish, and in English otherwise. The settings keep it in either, whatever Windows is in.
- **In place of Explorer, if you want.** The settings can put **Open in Estiba** in the menu of a folder in Explorer (Windows 11 keeps it under "Show more options"), and can make Estiba what opens folders: `Win+E`, and a folder opened from another program, then come here. Both are your own settings in Windows, so nobody is asked for administrator rights, and both are taken back from the same place, with what was set before put back. Give folders back before you move or delete `estiba.exe`, or folders stop opening. A program that asks for Explorer by name, as a browser does for "Show in folder", still gets Explorer.
- **The Recycle Bin first.** `Delete` moves files to the Recycle Bin. Deleting for good is a separate step that asks first and names the amount. A network share or a WSL folder has no Recycle Bin, and Windows would delete there for good without a word: Estiba says so and asks, as for any deletion that cannot be undone.
- **The Recycle Bin as a folder.** `Ctrl+B`, or **Recycle Bin** in the rail, lists what is in it: each item with the folder it was deleted from, when, and its size, a folder with everything in it. The preview works there as anywhere. `R` puts what you picked back where it was; an item whose place something else has taken stays in the bin, and Estiba says so. `Delete` there deletes for good, after it asks. The rail says how much the bin holds.
- **Archives as folders.** `Enter` on a zip, a 7z or a tar (plain, `.tar.gz` or `.tgz`) goes into it as into a folder: its folders and files with their sizes and dates, a folder with the size of everything in it, the filter, the orders and the three layouts. Nothing is unpacked to disk, and nothing in it can be changed. A text file shows in the preview, read straight from the archive. The path goes on through the archive, `D:\Backups\photos.zip\2024`, so it can be typed, bookmarked and handed to Estiba at start. An archive that is in the cloud is not downloaded to look inside.
- **Compress and extract.** `Z` makes a zip of what you selected, or of what is under the cursor, in the folder you are in. It takes the name of the one item, or of the folder when there are several. `E` on a zip, a 7z or a tar unpacks it there: what the archive has at its top when that is one thing, and otherwise a folder with the archive's name, so that its files do not scatter among yours. Inside an archive, `E` takes out what you picked, into the folder the archive is in. Both run in the queue of copies, with its progress, its pause and its stop, and both ask first when a name is taken. `Ctrl+Z` sends what was made to the Recycle Bin. Nothing is written outside the folder, whatever the archive says. A file kept in the cloud is left out of a zip and an archive kept there is not extracted, since either would be downloaded. An archive locked with a password is not extracted.
- **Network shares, WSL and long paths.** Type `\\server\share` or `\\wsl.localhost\Ubuntu` in the path field and browse, scan, copy and delete there. A place on another machine is asked in the background before it opens, and so are the network drives in the rail, so one that does not answer never holds the window. Paths longer than 260 characters work.
- **A warning when it matters.** Estiba tells you when something belongs to Windows or to an installed program, and when a program has it open, with the program's name. You see it when you mark the item, in the deletion list, and before it is deleted. It warns and leaves the decision to you.
- **Tabs, a filter, and a path you can type.** Estiba opens with the tabs you had last time, each on the file you left it on, with its second pane if it had one. Open a folder with Estiba while it is running and it becomes a tab in the window you have, not a second window. Sort a folder by name, size, date or type. Folders show their size while you browse, with no scan: Estiba measures the ones on show in the background, keeps what it found for the next visit, and measures a folder again when something inside it changes. After a scan the sizes come from the scan.
- **Cloud folders in the rail.** The folder that OneDrive, Dropbox, iCloud Drive or another provider keeps on this computer has a row of its own in the rail, under Cloud, with the name the provider gives it, and `Ctrl+G` lists it with the bookmarks. Estiba signs in to nothing: it opens the folder that the provider's own program keeps in step, so a provider with no program installed has no row.
- **Your bookmarks, and where you have been.** `Ctrl+D`, or the star beside the path, keeps the open folder in the rail, and takes it out again. `B` does the same for the file or folder under the cursor, so a file you keep going back to is one click away: its row in the rail shows it in its folder. A pinned file or folder that Estiba renames or moves stays pinned. Under the bookmarks the rail shows the folders you stopped in last, and `Ctrl+G` lists them with the bookmarks: pick one and you are there. A folder you only pass through on the way to another does not count. The bookmarks are kept with your settings, and the folders you have been in next to them, in `%APPDATA%\Estiba\visited.json`.
- **Search below a folder, by name or in the files.** `Ctrl+F` looks through the open folder and everything below it, with no scan needed: for names that have every word you type (`*.rs` and `report?.pdf` work too), or, after `Tab`, for a line of text inside the files, which comes with its number and the text in bold. What it finds takes the place of the folder's list and stays a list: sort it, filter it, select, mark, copy, rename and delete as anywhere else, with the preview beside it. `Ctrl+Enter` opens the folder a find is in, and `Esc` brings the folder back. A file kept in the cloud is never read for this.
- **Every file below a folder in one list.** `Ctrl+Shift+F` lays out all the files under the open folder, however deep, each with the folder it is in: the quick way to the largest or the newest of a whole tree.
- **What git says, next to each file.** In a repository, a file git sees as changed has a letter beside its name: `M` modified, `A` added, `?` not tracked, `!` in conflict, `I` ignored. A folder with changes somewhere inside has a dot, and the head of the list names the branch and how many commits it is ahead or behind. The preview says the same in words. Estiba asks the git you have installed, in the background, and again when something in the folder changes. Git is told to run nothing the repository names, and a repository whose own settings ask for a filter program is left without letters.
- **Compare two folders, and bring them together.** With two panes open, `Ctrl+Shift+D` looks through both folders and everything below them and lists what differs: what only one side has, and what is newer on one side, each with its size and date on both. Choose which way to copy: both ways, where each side gets what it lacks and what is newer on the other, or to one side only, where that side gets everything that is different. `Space` leaves a row out. The copies go through the queue like any other, and what a copy takes the place of goes to the Recycle Bin. Nothing is ever deleted to make two folders match: what only the receiving side has can be put on the deletion list with `M`, to review there. Files are told apart by size and date, not by reading them.
- **What Windows does with a file, one key away.** `Alt+Enter` opens the properties Windows has for what is selected, in one sheet when it is several files. `Shift+Enter` asks which program should open the file. `Y` copies its path, or the paths of everything selected, one to a line. `Ctrl+Shift+T` opens a terminal in the open folder: Windows Terminal where it is installed, the command prompt otherwise. All four are in the menu of a right click too.
- **Tags.** `T` gives the selected files and folders a tag: pick one from the list, or type a new name and press `Enter`. A tagged entry shows its tags after its name, and the preview lists them. `Shift+T`, or Tags in the rail, lists every tag with how many files have it; open one to see its files wherever they are, and `Enter` shows a file in its folder. Tags are kept in a file of Estiba's own, so nothing is written to your files, and they follow what Estiba renames, moves or deletes. A file renamed or moved by another program loses its tags.
- **Find any file by name.** `Ctrl+P`, or the magnifier beside the arrows, looks through everything a scan measured as you type: part of a name finds it wherever it is on the drive, with the folder it is in and its size. The words of a filter work too, so `.mp4 >1gb` lists the large videos. `Enter` shows it in its folder. It looks in what is scanned, so scan the drive first: a fast scan reads it in seconds, and from then on the list follows what changes on it.
- **Go to a folder by typing part of its name.** In that list, type a few letters and it narrows to the folders you have been in and the bookmarks whose name has them, like zoxide: the ones you go to most and went to last come first, so `Enter` is usually enough. A second word narrows by what the folder is in: `work notes` finds the `notes` under `work`.
- **Every command by name.** `Ctrl+Shift+P`, `?`, or **Commands** at the end of the status bar, lists what Estiba can do where you are, each with its keys. Type part of a name or a key, and `Enter` runs it.
- **Your own keys.** In that list, `F2` on a command, or a click on its keys, asks for a key and gives it to the command. Press a key the command already has and that one is taken away. `Delete`, or the arrow a changed command shows, gives it back the keys it started with. A key that another command uses in the same place is refused, with the name of that command. The status bar, the menu and the list name the keys as you left them, and they are kept with your settings.
- **Open.** The source code is MIT licensed.

Estiba is early. Drag and drop with other apps is not there yet, and neither are scans that read the NTFS file table. [ROADMAP.md](./ROADMAP.md) has the full list.

## Install

Download the installer from [Releases](https://github.com/UlloaSP/estiba/releases), the file that ends in `-setup.exe`, and run it. It installs for you alone, so it asks for no administrator rights. It puts Estiba in the Start menu, and Windows Settings can remove it again. The builds are not signed yet, so Windows may say it does not know who made them.

If you would rather install nothing, take the plain `.exe` from the same release: it is the whole app. The `.zip` holds that exe with this readme and the licence. Each release has all three for x64 and for ARM64.

After that, Estiba keeps itself up to date. It looks for a newer release when it starts and every two hours, downloads it in the background, and checks it against the release's checksums. Then **Restart to update** shows in the title bar. One click swaps the exe and brings back your tabs and your deletion list. Until you click, nothing changes.

Click the Estiba mark at the top left, or press `F1`, to see which version is running, to check now, or to switch channel. A nightly follows the nightlies unless you say otherwise.

| Channel | What it is                                                                                  |
| ------- | ------------------------------------------------------------------------------------------- |
| Stable  | Tagged `vX.Y.Z` and marked as the latest release.                                           |
| Nightly | Built from `develop` when it has changed, at most every six hours. Marked as a pre-release. |

The builds are not signed yet, so Windows may ask before it runs one for the first time. If Estiba runs from a folder it cannot write to, it tells you about the new version and links to it. An exe you built yourself never replaces itself.

### Build from source

You need the MSVC build tools. The Rust toolchain is pinned in `rust-toolchain.toml`, and rustup installs it on the first build.

```
cargo run --release
```

To open a folder at start, pass it: `cargo run --release -- D:\Photos`. It opens in a tab in front of the ones from last time, or in the Estiba that is already running.

## Keys

These are the keys Estiba starts with. To change one, open the list of commands with `Ctrl+Shift+P`, go to the command and press `F2`, then the key it should have. Press a key it already has and that one is taken away.

| Keys                         | What they do                         |
| ---------------------------- | ------------------------------------ |
| `↓` `↑` or `j` `k`, `PageDown` `PageUp` | Move the cursor, by a row or by a page |
| `→` `l` `Enter`              | Open the folder or file. A picture, music, a video, a PDF, a document or text opens in Estiba, with the whole window, and music and video start to play; `Esc` goes back. A zip, a 7z or a tar opens as a folder. The settings can hand files to their programs instead |
| `O`                          | Open the file in the program Windows opens it with |
| `←` `h` `Backspace`          | Go to the parent folder              |
| `←` `→` `h` `l` in thumbnails | Move across; `Enter` and `Backspace` change folder |
| `Home` `End` or `g` `Shift+G` | First, last                         |
| `Space` `Insert`             | Select. The settings can make `Space` look at the file instead |
| `Shift+↓` `Shift+↑` `Shift+PageDown` `Shift+PageUp` `Shift+Home` `Shift+End` | Select from where you started to the cursor. In thumbnails, `Shift` with `←` `→` too |
| `Ctrl+A` `Ctrl+I`            | Select all, invert the selection     |
| `Ctrl+C` `Ctrl+X` `Ctrl+V`   | Copy, cut, paste                     |
| `F2`                         | Rename; with several selected, rename them all |
| `Ctrl+Shift+N`               | New folder                           |
| `Ctrl+Z`                     | Undo the last file operation         |
| `Ctrl+J`                     | List the copies and moves: `Space` pauses one, `Delete` stops it |
| `V`                          | Next layout: columns, details, thumbnails |
| `F3`                         | Open a second pane, or close it      |
| `Tab`                        | Go to the other pane                 |
| `Ctrl+Shift+C` `Ctrl+Shift+X` | Copy, move to the other pane        |
| `Shift+Enter`                | Open with a program you choose       |
| `Alt+Enter`                  | Properties, as Windows shows them    |
| `Y`                          | Copy the path of what is selected    |
| `Ctrl+Shift+T`               | Open a terminal in the open folder   |
| `S` `Shift+S`                | Next sort order, reverse it          |
| `Shift+F10` `Menu`           | Menu for the item under the cursor; again for the menu Windows has for it |
| `P`                          | Play or pause the music or video     |
| `F`                          | Give the preview the whole view, and a picture the whole window; `F` or `Esc` to go back |
| `I`                          | Show or hide everything known of the file, under what the preview shows |
| `W`                          | Wrap the long lines of a text in the preview, or leave each on one line |
| `C`                          | Show a Markdown or HTML page as the text it is written as, or as the page |
| `←` `→`, `Home` `End` in a picture | Previous, next, first, last. The arrows move a picture that is larger than the window, and `PageUp` `PageDown` still change picture |
| `+` `=` `-` `0` `1` in a picture | Zoom in, in, out, fit the window, real size |
| `R` `Shift+R` in a picture   | Turn right, left. The file is not changed |
| `P` in a picture             | Start or stop the slideshow          |
| `,` `.`                      | Back, forward: 10 seconds, one page, one slide, one sheet, or one screen of bytes or of a document |
| `Ctrl+←` `Ctrl+→` `Ctrl+↑` `Ctrl+↓` on a sheet | Scroll it left, right, up, down |
| `Ctrl+Home` `Ctrl+End` on a sheet | Its start, its end              |
| `Ctrl+PageUp` `Ctrl+PageDown` on a sheet | Previous, next sheet     |
| `-` `+` `=`                  | Volume down, up, up                  |
| `M`                          | Mark or unmark for deletion          |
| `T`                          | Tag what is selected: `Enter` puts a tag on or takes it off |
| `Shift+T`                    | Every tag and the files that have it |
| `Delete`                     | Move to the Recycle Bin              |
| `Shift+Delete`               | Delete permanently, after confirming |
| `Ctrl+B`                     | Open the Recycle Bin; again to go back |
| `R` `Delete` in the Recycle Bin | Put back where it was; delete for good, after confirming |
| `Z` in a folder              | Compress what is selected to a zip in the folder |
| `E`                          | Extract the archive into the folder; in an archive, what is selected |
| `#`                          | Checksums of the file; again to copy SHA-256, then MD5 |
| `/`                          | Filter the folder, or the scan       |
| `Tab` `Shift+Tab`            | Next list or page, previous          |
| `Z` `Shift+Z`                | Zoom the map into the folder, out    |
| `A`                          | File types or ages; add a group, or every copy but one |
| `Ctrl+S` `Ctrl+Shift+S`      | Export the scan, save the map        |
| `C` `Shift+C`                | Compare with the scan before, or with a saved one |
| `Ctrl+O`                     | Open a saved scan in disk usage      |
| `Ctrl+L` `Alt+D`             | Type a path                          |
| `Ctrl+D`                     | Bookmark the open folder, or take it out of the bookmarks |
| `B`                          | Pin the file or folder under the cursor to the rail, or take it out |
| `Ctrl+G`                     | Go to a folder: type part of its name, `Enter` goes there, `Delete` forgets it |
| `Ctrl+P`                     | Find a file in the scan by part of its name, `Enter` shows it in its folder |
| `Ctrl+F`                     | Search below the open folder: `Tab` goes from names to the contents of files, `Enter` searches |
| `Ctrl+Shift+F`               | Every file below the open folder in one list, or the folder again |
| `Ctrl+Shift+D`               | Compare the folders of the two panes: `Tab` chooses which way to copy, `Space` leaves a row out, `Enter` copies, `M` marks what only the receiving side has |
| `Ctrl+Enter`                 | Open the folder of what a search found, with the cursor on it |
| `Ctrl+Shift+P` `?`           | List every command: type part of its name or its key, `Enter` runs it |
| `F2` `Delete` in that list   | Give the command a key or take one away; give it back the keys it started with |
| `Ctrl+H`                     | Show or hide hidden files            |
| `Ctrl+1` `Ctrl+2` `Ctrl+3`, or `Alt+1` `Alt+2` `Alt+3` | Browse, disk usage, deletion list |
| `Ctrl+T` `Ctrl+W` `Ctrl+Tab` `Ctrl+Shift+Tab` | New tab, close tab, next tab, previous tab |
| `Alt+←` `Alt+→` `Alt+↑`      | Back, forward, up to the parent folder |
| `F5`                         | Refresh, rescan in disk usage, or look for duplicates again |
| `Ctrl+R`                     | Read the folder and the drives again, from any view |
| `Enter`, a letter, `Ctrl+A`  | Scan the open folder, that drive, every drive |
| `Shift` and a letter         | Fast scan of that drive, as administrator |
| `Esc`                        | Back out, or stop a running scan or search |
| `Ctrl+,`                     | Settings                             |
| `F1`                         | Version and updates                  |
| `Ctrl+Q`                     | Quit                                 |

## "Why another file explorer?"

Windows Explorer makes you open a file to see it, and it cannot tell you where the space went. WizTree can, but in its own window, away from where you manage your files. ranger gets moving around right, in a terminal.

Estiba puts the three in one window. The folder you are cleaning up is the folder you are standing in.

## Documentation

- [Roadmap](./ROADMAP.md): what works and what is missing
- [Design](./design/DESIGN.md): colours, type, layout and the rules behind them
- [Contributing](./CONTRIBUTING.md): branches, pull requests and releases
- [AGENTS.md](./AGENTS.md): how to work in this repository, for coding agents and for people

## Contributing

One person maintains Estiba, so small and focused changes are the ones that get merged. For anything larger, open an issue first.

- Read [CONTRIBUTING.md](./CONTRIBUTING.md) before you open a pull request. Pull requests go to `develop`.
- Report bugs and ask for features in [Issues](https://github.com/UlloaSP/estiba/issues).

## License

The source code is licensed under the [MIT License](./LICENSE). The bundled fonts, Atkinson Hyperlegible Next and Mono, are under the [SIL Open Font License](./assets/fonts/OFL.txt). The icons are from Lucide, under the [ISC license](./assets/icons/LICENSE).
