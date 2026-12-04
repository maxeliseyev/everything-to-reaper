-- @description Import Pro Tools, Cubase, Nuendo or Ableton Live project
-- @about Keep the everything-to-reaper executable beside this action.

local TITLE = "Импорт проекта в REAPER"
local function message(text) return reaper.MB(text, TITLE, 0) end

local function select_output(src)
  local stem, ext = src:match("^(.*)%.([^./\\]+)$")
  if not ext then return nil, "Выберите файл .ptx, .ptf, .cpr, .npr или .als." end
  local lower = ext:lower()
  if lower == "ptx" or lower == "ptf" then ext = lower
  elseif lower ~= "cpr" and lower ~= "npr" and lower ~= "als" then return nil, "Выберите файл .ptx, .ptf, .cpr, .npr или .als." end

  local base = stem .. " (from " .. ext .. ")"
  local out = base .. ".rpp"
  if not reaper.file_exists(out) then return out, nil, true end

  local answer = reaper.MB("Проект уже импортировали:\n" .. out ..
    "\n\nДа — открыть готовый проект, не меняя его.\nНет — создать новый .rpp.", TITLE, 3)
  if answer == 6 then return out, nil, false end
  if answer ~= 7 then return end
  local n = 2
  repeat
    out = base .. " " .. n .. ".rpp"
    n = n + 1
  until not reaper.file_exists(out)
  return out, nil, true
end

local function executable()
  local _, script_path = reaper.get_action_context()
  local dir = script_path:match("^(.*[/\\])") or "./"
  local windows = reaper.GetOS():match("^Win")
  return dir .. "everything-to-reaper" .. (windows and ".exe" or "")
end

local function import(src, out)
  local runner = executable()
  if not reaper.file_exists(runner) then
    return nil, "Рядом с Lua-скриптом не найден конвертер:\n" .. runner
  end
  -- REAPER ExecProcess accepts a command line rather than a vector of arguments.
  -- Pass selected filenames as data, so REAPER never parses them as arguments.
  local request = os.tmpname()
  if not request then return nil, "Не удалось выделить временный файл." end
  if runner:find('["\r\n]') or request:find('["\r\n]') then
    os.remove(request)
    return nil, "Путь к конвертеру или временной папке содержит кавычку или перенос строки."
  end
  local file, err = io.open(request, "wb")
  if not file then
    os.remove(request)
    return nil, "Не удалось создать запрос: " .. tostring(err)
  end
  local ok, write_err = file:write(src, "\0", out)
  local closed, close_err = file:close()
  if not ok or not closed then
    os.remove(request)
    return nil, "Не удалось записать запрос: " .. tostring(write_err or close_err)
  end
  local launched, result = pcall(reaper.ExecProcess, '"' .. runner .. '" --reaper-request "' .. request .. '"', 180000)
  os.remove(request)
  if not launched or not result or result == "" then
    return nil, "Не удалось запустить конвертер или он не уложился в 3 минуты."
  end
  local code, text = result:match("^(%-?%d+)\r?\n(.*)$")
  if code ~= "0" or not reaper.file_exists(out) then
    return nil, "Не удалось импортировать проект:\n\n" .. (text or result):sub(1, 1600)
  end
  return tonumber(text:match("не найдено: (%d+)")) or 0
end

local function open_project(out)
  local project, filename = reaper.EnumProjects(-1)
  if filename == out then return end
  if filename ~= "" or reaper.CountTracks(project) > 0 or reaper.IsProjectDirty(project) ~= 0 then
    local get, set = reaper.SNM_GetIntConfigVar, reaper.SNM_SetIntConfigVar
    local pref = get and set and get("newprojdo", -1) or -1
    if pref >= 0 then set("newprojdo", pref & ~2) end
    reaper.Main_OnCommand(40859, 0) -- New project tab
    if pref >= 0 then set("newprojdo", pref) end
    if reaper.EnumProjects(-1) == project then
      return message("Не удалось открыть новую вкладку. Текущий проект не изменён.\nРезультат: " .. out)
    end
  end
  reaper.Main_openProject(out)
end

local picked, src = reaper.GetUserFileNameForRead("", TITLE .. " — .ptx, .ptf, .cpr, .npr, .als", "")
if not picked then return end
local out, err, convert = select_output(src)
if err then return message(err) end
if not out then return end
if convert then
  local missing, failure = import(src, out)
  if failure then return message(failure) end
  if missing > 0 then
    message("Не найдено аудиофайлов: " .. missing .. ". Список — в отчёте рядом с .rpp.")
  end
end
open_project(out)
