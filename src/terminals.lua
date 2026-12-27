local terminal = "com.superlogical.terminal"
-- Long scrollback is cut to about this many bytes, counted from the end.
local max_screen = 1000000
local panes = {}

local function read_screen(target)
  local screen = rex.block.call(terminal, "format", {
    session_id = target.session_id,
    block_id = target.block_id,
    format = "vt",
    trim = true,
    unwrap = true,
    max_bytes = 900000,
  })
  if not screen then return "" end
  if not screen.id then return screen.content end

  local parts = {}
  local offset = math.max(0, screen.total - max_screen)
  repeat
    local part = rex.block.call(terminal, "blob_read", {
      session_id = target.session_id,
      block_id = target.block_id,
      id = screen.id,
      offset = offset,
      max_bytes = 900000,
    })
    if not part then break end
    parts[#parts + 1] = part.data
    offset = offset + #part.data
  until part.eof
  return table.concat(parts)
end

local function read_pane(session, block)
  local target = { session_id = session.session_id, block_id = block.block_id }
  local process = rex.block.call(terminal, "process", target)
  if not process then return end
  -- There is none when the pane stayed open after its program exited.
  local program = process.foreground or {}
  if block.block_id == os.getenv("REX_BLOCK") or program.name == "rex-search" then return end

  local title = rex.block.call(terminal, "title", target)
  local size = rex.block.call(terminal, "size", target)
  local status = rex.block.call(terminal, "program_status", target)
  panes[#panes + 1] = {
    session_id = session.session_id,
    session_label = session.label,
    window_id = block.window_id,
    block_id = block.block_id,
    title = title and title.title or "",
    program = program.argv0 or "",
    cwd = program.cwd or "",
    columns = size and size.columns or 0,
    -- The first record is the program's own, and its tasks follow.
    status = status and status.records and status.records[1],
    screen = read_screen(target),
  }
end

for _, session in ipairs(assert(rex.call("session.list")).sessions) do
  -- A session or a pane that closes in the meantime is left out.
  rex.call("session.attach", { session_id = session.session_id })
  local list = rex.call("session.list_blocks", { session_id = session.session_id })
  for _, block in ipairs(list and list.blocks or {}) do
    if block.creator_name == terminal and block.window_id then
      read_pane(session, block)
    end
  end
end

-- An empty table is encoded as an object, so print nothing instead.
if #panes > 0 then return panes end
