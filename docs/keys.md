# Getting the keys

**Your files are decrypted already? Then you need no keys and can skip this page.** Open the folder
with your files in CitrusTool, select one and press **Unpack**. `citrustool info <file>` says
`Missing keys  none` for such a file.

CitrusTool ships no keys, no firmware and no game content. To read encrypted titles it needs the
keys of your own console. There are two ways to give them to it:

| Way | For whom | What you need |
|---|---|---|
| [A: from your emulator](#way-a-from-your-emulator) | You already play your own dumped games in Azahar, AzaharPlus or Citra with a key file | The emulator's key file |
| [B: from your console](#way-b-from-your-console) | You have a New 3DS, New 3DS XL, New 2DS XL with custom firmware | GodMode9 and the script below |

An Old 3DS, 3DS XL or 2DS works only through way A for now: `keys derive` reads New 3DS dumps only.

Both ways end in the same place: a key file `keys.txt` (and, if you have seed-encrypted titles,
`seeddb.bin`) in CitrusTool's config folder:

| System | Config folder |
|---|---|
| Linux | `~/.config/citrustool/` |
| Windows | `%APPDATA%\citrustool\config\` |
| macOS | `~/Library/Application Support/citrustool/` |

Keep that folder, the emulator's key file and every console dump private. Never share, upload or
commit them.

## Way A: from your emulator

Use this if your emulator already decrypts your own games with a key file you made from your
console.

1. Find the key file in the emulator's user folder, in `sysdata/`:

   | Emulator | Linux | Windows | macOS | File |
   |---|---|---|---|---|
   | AzaharPlus | `~/.local/share/azaharplus-emu/` | `%APPDATA%\AzaharPlus\` | `~/Library/Application Support/AzaharPlus/` | `sysdata/keys.txt` |
   | Azahar | `~/.local/share/azahar-emu/` | `%APPDATA%\Azahar\` | `~/Library/Application Support/Azahar/` | `sysdata/keys.txt` |
   | Citra | `~/.local/share/citra-emu/` | `%APPDATA%\Citra\` | `~/Library/Application Support/Citra/` | `sysdata/aes_keys.txt` |

   If there is no such file, the emulator runs on keys of its own that CitrusTool cannot read: take
   way B.
2. Import it:
   - **GUI:** CitrusTool menu → **Keys and seeds** → **Import key file…**, pick the file.
   - **Command line:**

     ```sh
     citrustool keys import ~/.local/share/azahar-emu/sysdata/keys.txt
     ```

   Both formats (Azahar's `keys.txt` with its `:AES` section, Citra's `aes_keys.txt`) are read.
   CitrusTool writes its own copy; the emulator's file stays as it is. `--force` replaces a key
   file CitrusTool already has.
3. Seeds (only needed for seed-encrypted titles): if the emulator's
   `sysdata/` holds a `seeddb.bin`, copy it into CitrusTool's config folder next to `keys.txt`.
4. [Check the result](#check-the-result).

## Way B: from your console

This reads the files the keys are made from directly from your console. Nothing on the console is
changed.

### What you need

- A **New** 3DS, New 3DS XL or New 2DS XL with **boot9strap** and **Luma3DS** installed. If you do
  not have them yet, follow [3ds.hacks.guide](https://3ds.hacks.guide).
- **GodMode9 v2.2.0 or newer** (the version with Lua scripts), started through boot9strap: hold
  **START** while the console boots, or start it from the Luma3DS chainloader.
- An SD card with a few MB free, and a way to copy files between it and your computer.

### Steps

1. Copy the script [`tools/gm9/CitrusToolDump.lua`](../tools/gm9/CitrusToolDump.lua) (also printed
   in full [below](#the-script)) to the SD card, into `0:/gm9/luascripts/`. Create the folder if it
   is missing.
2. Put the SD card back, hold **START** and power the console on to boot GodMode9.
3. Press **HOME**, choose **Lua scripts…**, then **CitrusToolDump**.
4. Read the first screen and confirm with **A**. The script copies:

   | File | From | What it is |
   |---|---|---|
   | `boot9.bin` | `M:/boot9.bin` | The ARM9 boot ROM (64 KiB) |
   | `firm_<id>_<n>.app`, `.tmd` | `1:/title/00040138/…` | NATIVE_FIRM and SAFE_MODE_FIRM of your console type |
   | `sector0x96.bin`, `sector0x96_raw.bin` | `S:/` | The New 3DS secret sector, as GodMode9 shows it and raw |
   | `seeddb.bin` | built by GodMode9 | Seeds of the seed-encrypted titles installed on the console, if any |
   | `citrustool-dump.txt` | | A report: versions, sizes, SHA-256 hashes, problems |

   All of it goes into a new folder `0:/gm9/out/citrustool-<date>-<time>/`. If an older
   `0:/gm9/out/seeddb.bin` exists, the script asks before it replaces it.
5. Wait for **Done, no problems.** If it says **Done with N problem(s)**, read
   `citrustool-dump.txt` in that folder (see [When something goes wrong](#when-something-goes-wrong)).
6. Power off, put the SD card into your computer and copy the whole `citrustool-<date>-<time>`
   folder to your computer.
7. Make the keys:
   - **GUI:** CitrusTool menu → **Keys and seeds** → **Use console dump…**, pick the folder.
   - **Command line:**

     ```sh
     citrustool keys derive ~/Downloads/citrustool-20261217-143000
     ```

   CitrusTool checks every file against the sizes and hashes it expects, derives the keys, writes
   `keys.txt` and copies `seeddb.bin` next to it. It prints the names of the keys, never their
   values. `--force` replaces a key file CitrusTool already has.
8. Delete the dump folder from the SD card (and keep the copy on your computer private, or delete
   it too once the keys work).
9. [Check the result](#check-the-result).

Installed a new seed-encrypted game later? Run the script again and derive with `--force`, or copy
only its fresh `seeddb.bin` into the config folder.

### When something goes wrong

| Message | What to do |
|---|---|
| `M:/boot9.bin is not available` | GodMode9 was not started through boot9strap. Hold START while powering on. |
| `This is a developer unit` | Developer consoles have other keys; CitrusTool works with retail consoles only. |
| `no NATIVE_FIRM .app found` | The system title could not be read; check `citrustool-dump.txt` and run the script again. |
| `this is an Old 3DS dump` (on the computer) | `keys derive` reads New 3DS dumps only; use way A. |
| `this folder is not a console dump` (on the computer) | Another folder was picked, for example one with games. Pick the folder the script wrote, `citrustool-<date>-<time>`. If your files are decrypted, you do not need this step at all. |
| `the dump folder has no …` or `… must be … bytes` (on the computer) | Copy the whole folder again; a file did not arrive complete. |
| `… files matching …; keep exactly one` (on the computer) | The folder holds files of two dumps; use one dump folder as the script wrote it. |
| `seeddb.bin not built` in the report | Fine if no seed-encrypted titles are installed. |

## Check the result

```sh
citrustool keys status
```

lists every key CitrusTool needs and whether it is present, plus the number of seeds. In the GUI
the header shows **Keys ready** once the keys are in place. Then open a title: `citrustool info
<title>` or select it in the GUI.

To use the same keys in an emulator, export them: **Keys and seeds → Export key file…** or
`citrustool keys export <file>` (Azahar's `keys.txt` or Citra's `aes_keys.txt`).

## The script

This is the complete `tools/gm9/CitrusToolDump.lua`. Save it as `CitrusToolDump.lua` in
`0:/gm9/luascripts/` on the SD card.

```lua
-- CitrusToolDump.lua
--
-- Copies the console files CitrusTool needs to derive its keys onto the SD card:
--   * boot9.bin                 (ARM9 bootrom, from M:)
--   * NATIVE_FIRM and SAFE_MODE_FIRM .app and .tmd (from SysNAND CTRNAND, titles 00040138/00000002,
--     00040138/00000003 on Old 3DS and 00040138/20000002, 00040138/20000003 on New 3DS)
--   * sector0x96.bin            (New 3DS secret sector, as GodMode9 presents it, from S:)
--   * sector0x96_raw.bin        (the same sector read raw from S:/nand.bin)
--   * seeddb.bin                (seeds of installed seed-encrypted titles, if any)
--   * citrustool-dump.txt       (report: versions, file sizes, SHA-256 hashes, problems)
--
-- The script only reads from the console. Its only writes go to a new folder
-- 0:/gm9/out/citrustool-<date>-<time>/ on the SD card. The one exception is seeddb.bin:
-- GodMode9 always builds it in 0:/gm9/out. If one already exists there, the script asks first.
--
-- Requirements: GodMode9 v2.2.0 or newer (Lua support), started through boot9strap.
-- Run it from the HOME menu: "Lua scripts..." (place it in 0:/gm9/luascripts/).
--
-- The dumped files are copyrighted Nintendo data and the basis for decryption keys.
-- Keep them private.

local OUT = GM9OUT .. "/citrustool-" .. util.get_datestamp() .. "-" .. util.get_timestamp()

local SECTOR_0X96_OFFSET = 0x96 * 0x200
local SECTOR_SIZE = 0x200
local BOOT9_SIZE = 0x10000

-- SHA-256 of S:/sector0x96.bin on a healthy New 3DS, taken from GodMode9's own
-- sample script resources/sample/HelloBranching.gm9. Used for information only.
local SECTOR_0X96_REFERENCE_SHA256 = "82F2730D2C2DA3F30165F987FDCCAC5CBAB24B4E5F65C981CD7BE6F438E6D9D3"

-- FIRM titles under 1:/title/00040138/. The ones matching the console type are required.
local FIRM_TITLES = {
    { tid = "00000002", name = "NATIVE_FIRM", console = "O3DS" },
    { tid = "00000003", name = "SAFE_MODE_FIRM", console = "O3DS" },
    { tid = "20000002", name = "NATIVE_FIRM", console = "N3DS" },
    { tid = "20000003", name = "SAFE_MODE_FIRM", console = "N3DS" },
}

local report = {}
local problems = {}

local function note(line)
    report[#report + 1] = line
end

local function problem(line)
    problems[#problems + 1] = line
    note("PROBLEM: " .. line)
end

local function sha256_hex(path)
    return util.bytes_to_hex(fs.hash_file(path, 0, 0)):upper()
end

local function basename(path)
    return path:match("[^/]+$") or path
end

-- Creates a new file. GodMode9's io.open cannot create files (its write mode
-- truncates first, which fails for missing files); fs.write_file creates them.
local function write_file(path, data)
    fs.write_file(path, 0, data)
end

-- Copies src to OUT/name and records its size and SHA-256. Returns true on success.
local function grab(src, name, expected_size)
    if not fs.exists(src) then
        problem(src .. " not found")
        return false
    end
    local dst = OUT .. "/" .. name
    local ok, err = pcall(fs.copy, src, dst, { no_cancel = true })
    if not ok then
        problem("copying " .. src .. " failed: " .. tostring(err))
        return false
    end
    local size = fs.stat(dst).size
    note(string.format("%s <- %s, %d bytes, sha256 %s", name, src, size, sha256_hex(dst)))
    if expected_size and size ~= expected_size then
        problem(string.format("%s has %d bytes, expected %d", name, size, expected_size))
    end
    return true
end

local function dump_firm_titles()
    for _, firm in ipairs(FIRM_TITLES) do
        local dir = "1:/title/00040138/" .. firm.tid .. "/content"
        local required = firm.console == CONSOLE_TYPE
        local found_app = false
        if fs.exists(dir) then
            for _, pattern in ipairs({ "*.app", "*.tmd" }) do
                for _, entry in ipairs(fs.find_all(dir, pattern)) do
                    local src = entry:find(":") and entry or (dir .. "/" .. entry)
                    if grab(src, "firm_" .. firm.tid .. "_" .. basename(src)) and pattern == "*.app" then
                        found_app = true
                    end
                end
            end
        else
            note(dir .. " does not exist")
        end
        if required and not found_app then
            problem("no " .. firm.name .. " .app found in " .. dir)
        end
    end
end

local function dump_secret_sector()
    if CONSOLE_TYPE ~= "N3DS" then
        note("Old 3DS: no secret sector, skipped")
        return
    end
    if grab("S:/sector0x96.bin", "sector0x96.bin", SECTOR_SIZE) then
        local hash = sha256_hex(OUT .. "/sector0x96.bin")
        if hash == SECTOR_0X96_REFERENCE_SHA256 then
            note("sector0x96.bin matches GodMode9's reference hash")
        else
            note("sector0x96.bin differs from GodMode9's reference hash (CitrusTool will check it)")
        end
    end
    local ok, err = pcall(function()
        local raw = fs.read_file("S:/nand.bin", SECTOR_0X96_OFFSET, SECTOR_SIZE)
        local dst = OUT .. "/sector0x96_raw.bin"
        write_file(dst, raw)
        note(string.format("sector0x96_raw.bin <- S:/nand.bin@%X:%X, sha256 %s",
            SECTOR_0X96_OFFSET, SECTOR_SIZE, sha256_hex(dst)))
    end)
    if not ok then
        problem("reading the raw secret sector failed: " .. tostring(err))
    end
end

local function dump_seeddb()
    local built = GM9OUT .. "/seeddb.bin"
    local existed = fs.exists(built)
    if existed and not ui.ask(built .. " already exists.\nReplace it with a fresh dump?") then
        grab(built, "seeddb.bin")
        note("seeddb.bin: existing file copied, not freshly dumped")
        return
    end
    local ok, err = pcall(fs.key_dump, "seeddb.bin", { overwrite = existed })
    if not ok then
        note("seeddb.bin not built (" .. tostring(err) .. "); fine if no seed-encrypted titles are installed")
        return
    end
    grab(built, "seeddb.bin")
end

local function write_report()
    local lines = {
        "CitrusTool console dump",
        "GodMode9: " .. GM9VER,
        "Console type: " .. CONSOLE_TYPE,
        "Started via: " .. ((HAX and HAX ~= "") and HAX or "(unknown)"),
        "Date: " .. util.get_datestamp() .. " " .. util.get_timestamp(),
        "",
    }
    for _, line in ipairs(report) do
        lines[#lines + 1] = line
    end
    lines[#lines + 1] = ""
    lines[#lines + 1] = string.format("%d problem(s)", #problems)
    write_file(OUT .. "/citrustool-dump.txt", table.concat(lines, "\n") .. "\n")
end

local function main()
    ui.echo("CitrusTool dump\n\nCopies boot9.bin, NATIVE_FIRM, SAFE_MODE_FIRM,\nthe secret sector and seeddb.bin to:\n"
        .. OUT .. "\n\nNothing on the console is changed.")
    if not ui.ask("Start the dump?") then
        return
    end
    if IS_DEVKIT then
        ui.echo("This is a developer unit. CitrusTool expects a retail console.\nStopped.")
        return
    end
    if not fs.exists("M:/boot9.bin") then
        ui.echo("M:/boot9.bin is not available.\nStart GodMode9 through boot9strap and try again.\nStopped.")
        return
    end
    fs.mkdir(OUT)

    grab("M:/boot9.bin", "boot9.bin", BOOT9_SIZE)
    dump_firm_titles()
    dump_secret_sector()
    dump_seeddb()
    write_report()

    if #problems == 0 then
        ui.echo("Done, no problems.\n\nFiles are in:\n" .. OUT
            .. "\n\nCopy this folder to your PC.\nDo not share these files.")
    else
        ui.echo(string.format("Done with %d problem(s).\n\nDetails: %s/citrustool-dump.txt",
            #problems, OUT))
    end
end

local ok, err = pcall(main)
if not ok then
    ui.echo("CitrusTool dump stopped with an error:\n" .. tostring(err))
end
```
