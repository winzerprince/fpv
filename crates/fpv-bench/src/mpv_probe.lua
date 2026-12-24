-- Loaded into mpv by fpv-bench. Prints FPVBENCH marker lines that the harness
-- timestamps and parses. Mode comes from the FPVBENCH_MODE environment variable:
--   startup  : quit as soon as the first frame is up
--   playback : print drop/sync counters twice a second
--   seek     : do a fixed series of seeks and time each one
local mode = os.getenv("FPVBENCH_MODE") or "playback"

local function num(prop)
    return mp.get_property_number(prop, 0)
end

-- Seek targets as fractions of the file length: a mix of forward and backward
-- jumps, short and long.
local targets = { 0.10, 0.50, 0.25, 0.80, 0.40 }
local next_target = 1
local seek_started = nil
local first_frame_seen = false

local function do_seek()
    if next_target > #targets then
        print("FPVBENCH seek_done")
        mp.command("quit")
        return
    end
    local pos = num("duration") * targets[next_target]
    next_target = next_target + 1
    seek_started = mp.get_time()
    mp.commandv("seek", tostring(pos), "absolute")
end

-- mpv fires "playback-restart" when playback (re)starts after a load or seek,
-- i.e. once the first new frame is ready to show.
mp.register_event("playback-restart", function()
    if not first_frame_seen then
        first_frame_seen = true
        print("FPVBENCH first_frame")
        if mode == "startup" then
            mp.command("quit")
        elseif mode == "seek" then
            mp.add_timeout(1.0, do_seek)
        end
        return
    end
    if seek_started then
        print(string.format("FPVBENCH seek ms=%.1f", (mp.get_time() - seek_started) * 1000))
        seek_started = nil
        mp.add_timeout(0.5, do_seek)
    end
end)

if mode == "playback" then
    mp.add_periodic_timer(0.5, function()
        if not first_frame_seen then return end
        print(string.format(
            "FPVBENCH stats drop_vo=%d drop_dec=%d mistimed=%d delayed=%d avsync=%.4f",
            num("frame-drop-count"), num("decoder-frame-drop-count"),
            num("mistimed-frame-count"), num("vo-delayed-frame-count"), num("avsync")))
    end)
end
