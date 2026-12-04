-- Run from the repository root: lua tests/reaper_action.lua
local function run(case)
  local files = case.files or {}
  local dialogs, opened = {}, {}
  local runner = "/bundle/everything-to-reaper"
  local calls, tabs, project = 0, 0, {}
  if case.runner ~= false then files[runner] = true end
  reaper = {
    GetUserFileNameForRead = function() return case.src ~= nil, case.src end,
    get_action_context = function() return false, "/bundle/Import project to REAPER.lua" end,
    GetOS = function() return "OSX-arm64" end,
    file_exists = function(p) return files[p] or false end,
    MB = function(text, _, buttons)
      dialogs[#dialogs + 1] = text
      if buttons == 3 then return case.answer end
    end,
    EnumProjects = function() return project, case.current or "" end,
    CountTracks = function() return 0 end,
    IsProjectDirty = function() return case.dirty and 1 or 0 end,
    Main_OnCommand = function(code)
      assert(code == 40859)
      tabs = tabs + 1
      if not case.tab_failure then project = {} end
    end,
    Main_openProject = function(p) opened[#opened + 1] = p end,
    ExecProcess = function(command, timeout)
      local path = command:match('^"/bundle/everything%-to%-reaper" %-%-reaper%-request "([^"]+)"$')
      assert(path and timeout == 180000)
      calls = calls + 1
      local request = assert(io.open(path, "rb"))
      assert(request:read("a") == case.src .. "\0" .. case.out)
      request:close()
      if case.failure then return "1\nОшибка тестовой конвертации" end
      files[case.out] = true
      return "0\nИспользуется аудиофайлов: 2; не найдено: " .. (case.missing or 0)
    end,
  }
  dofile("reaper/Import project to REAPER.lua")
  assert(calls == (case.calls or 0))
  assert(tabs == (case.tabs or 0))
  assert(#opened == (case.opens and 1 or 0))
  if case.opens then assert(opened[1] == case.out) end
  assert(#dialogs == (case.dialogs or 0))
end

run({})
run({src = "/music/readme.txt", dialogs = 1})
run({src = "/music/My \"rough\" $mix.PTX", out = '/music/My "rough" $mix (from ptx).rpp', calls = 1, opens = true, missing = 1, dialogs = 1})
run({src = "/music/Project.NPR", out = "/music/Project (from NPR).rpp", calls = 1, opens = true, current = "/music/Other.rpp", tabs = 1})
run({src = "/music/Project.NPR", out = "/music/Project (from NPR).rpp", calls = 1, current = "/music/Other.rpp", tabs = 1, tab_failure = true, dialogs = 1})
run({src = "/music/Project.cpr", out = "/music/Project (from cpr).rpp", calls = 1, failure = true, dialogs = 1})
run({src = "/music/Project.cpr", runner = false, dialogs = 1})
run({src = "/music/Set.als", out = "/music/Set (from als).rpp", calls = 1, opens = true})
run({src = "/music/Project.ptf", out = "/music/Project (from ptf).rpp", answer = 6,
  files = { ["/music/Project (from ptf).rpp"] = true }, opens = true, dirty = true, tabs = 1, dialogs = 1})
run({src = "/music/Project.ptf", out = "/music/Project (from ptf) 3.rpp", answer = 7,
  files = { ["/music/Project (from ptf).rpp"] = true, ["/music/Project (from ptf) 2.rpp"] = true }, calls = 1, opens = true, dialogs = 1})
run({src = "/music/Project.ptf", answer = 2, files = { ["/music/Project (from ptf).rpp"] = true }, dialogs = 1})

print("REAPER action: 11 scenarios passed")
