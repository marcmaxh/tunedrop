# Manual checklist for Dad's PC

Things only a real Windows PC with iTunes can prove. Tick them off once per
milestone (and after FFmpeg or Tauri upgrades).

## Installer (milestone 2)

- [ ] Download `Tunedrop_…_x64-setup.exe` from the latest release.
- [ ] Windows shows "Windows protected your PC" → **More info → Run anyway** works.
- [ ] Installs without an administrator prompt; a Start menu entry appears.
- [ ] Tunedrop opens in under ~2 seconds, no black console window at any point.
- [ ] Text is large and sharp at his display scaling (check Settings → Display → Scale).
- [ ] Opening Tunedrop a second time just brings the first window to the front.

## Adding music

- [ ] Drag an album folder from Explorer onto the window: it highlights, then shows the album with cover.
- [ ] Drag a few loose files; drag a folder of folders.
- [ ] "Choose songs…" and "Choose a folder…" work.
- [ ] Typing an artist in the search bar lists the matching folders in Downloads within a second or two; tick some, **Add these N** adds them all.
- [ ] An album with accents or odd characters in names (é, ø, :, ?) shows correctly.
- [ ] A non-music file mixed in shows up under "could not be read", the rest still works.

## Converting

- [ ] One click on **Convert** (MP3 best) finishes; **Open folder** opens Explorer at the album.
- [ ] Files play in Windows Media Player; titles, track numbers and cover are right.
- [ ] Cancel half-way: no half-finished files left in the folder.
- [ ] Convert the same album again: Tunedrop asks what to do with songs that are already there.
- [ ] An MP3 album with the default choice is "Kept as it is" (no bigger files).
- [ ] Apple Lossless from a hi-res FLAC: plays in iTunes.

## Updates

- [ ] Publish a newer release; within a minute of starting, "A new version of Tunedrop is ready" appears.
- [ ] **Update now** installs and restarts Tunedrop (note whether Windows shows any warning).

## Report

- [ ] **Save report for Marc** saves a zip (no music inside) that contains logs and file details.

## iTunes (milestone 3)

- [ ] First Convert with "Add to iTunes" on asks for the folder; the picker opens in Music › iTunes › iTunes Media.
- [ ] Picking "iTunes Media" or "iTunes" (one level too high) still finds "Automatically Add to iTunes".
- [ ] Picking an unrelated folder asks "Use it anyway?".
- [ ] The chosen folder is remembered after restarting Tunedrop.
- [ ] With iTunes open: "Handing the songs to iTunes…", then "N songs added to iTunes."
- [ ] Untick "Add to iTunes": songs go to the save folder instead; the choice is remembered for that profile.
- [ ] A FLAC profile shows "iTunes can't play this format" and saves to the folder.
- [ ] Drop an unsupported file into the iTunes folder by hand once, to see how iTunes uses "Not Added" (dated subfolders or not).
- [ ] Converted songs appear in iTunes with cover, album artist, track/disc numbers (0.5.1 fixed covers missing in iTunes: cover frame now written like iTunes/Mp3tag do).
- [ ] Sync to iPhone: covers and album grouping correct on the phone.
- [ ] With iTunes closed: songs appear next time iTunes opens.
- [ ] A gapless/continuous album plays without gaps or clicks in iTunes.

## Album details (milestone 4)

- [ ] Drop an album with incomplete tags: "Looking up album details…", then "Missing details found online. [Check details]".
- [ ] Convert opens "Check the album details" first; **Accept all missing** converts with the gaps filled.
- [ ] Existing values are never changed unless ticked; a filled field can't be emptied.
- [ ] Choosing another edition updates the suggestions and the cover.
- [ ] "Keep what I have" converts with the original tags and doesn't ask again for that album.
- [ ] Without internet: no lookup message gets in the way; "Edit details" still lets him type tags.
- [ ] A complete, tagged album with a cover triggers no lookup and no question.
- [ ] Album grouping and covers look right in iTunes and on the iPhone after accepting suggestions.

## Albums in one file (milestone 5)

- [ ] FLAC/APE/WavPack + .cue: the card says "Will be split into N songs (from the cue sheet)"; titles shown under "N songs".
- [ ] A cue sheet in Windows-1250/1252 (accents, č ř ž) shows correct titles.
- [ ] "Don't split" converts the file as one song; "Change…" opens the editor.
- [ ] A long file without cue sheet: "This looks like a whole album in one file. [Split into songs…]" — never split without asking.
- [ ] The editor proposes times (from the track list online, or pauses with a warning); "▶ Listen" plays a few seconds around each point.
- [ ] Converted songs from a continuous (live/gapless) album play without gaps or clicks in iTunes — MP3 and AAC.
- [ ] Gapless playback on the iPhone for the same album.

## Polish (milestone 6)

- [ ] The installer is now about 10 MB instead of 99 MB; installing and updating still work.
- [ ] A DSD album (DSF) to Apple Lossless: plays in iTunes, sounds as loud as normal CDs, no hiss or distortion.
- [ ] Every format he has (FLAC, DSF, MP3, M4A, WMA, APE…) still converts with the small FFmpeg.
- [ ] Nowhere on screen shows raw text like "ui.something".

## YouTube (0.7)

- [ ] First use: "Setting up YouTube support (one time only…)" then results; later uses start right away.
- [ ] Search words (e.g. an obscure artist) list videos; ticking a few and downloading puts each in its own folder.
- [ ] A YouTube Music album link (music.youtube.com/playlist?list=OLAK5uy_…) shows "Album", all songs ticked, track numbers right after download.
- [ ] A normal playlist becomes one compilation ("Various Artists"); a channel link lists the channel's videos.
- [ ] "As on YouTube: AAC" songs go into iTunes unchanged (no conversion), with a square cover.
- [ ] Titles like "Artist - Song (Official Video) [HD]" end up as artist "Artist", title "Song".
- [ ] Cancel during a download leaves nothing half-finished in Music › Tunedrop › YouTube.
- [ ] If YouTube downloads stop working one day, restarting Tunedrop the next day (yt-dlp updates itself daily) usually fixes it.
- [ ] Search results show pictures; **▶ Listen** plays about half a minute within a few seconds, **Stop** stops it.
- [ ] A full-album video with chapters says how many songs it will be split into, and arrives in iTunes as separate songs with the right titles.
- [ ] A song that failed (e.g. pull the network cable half-way) downloads after **Try again**.
- [ ] Looking up an album or playlist again: songs downloaded before are marked and not ticked.
- [ ] Converting an album that went to iTunes before asks "You already added …"; **Leave them out** adds nothing twice.
