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
