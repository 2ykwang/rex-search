-- Written by `rex-search install`, which replaces this file. Change the settings
-- where init.lua calls setup instead.
local program = "@PROGRAM@"
local label = "rex-search"
local terminal = "com.superlogical.terminal"

-- A pane can have the label without being a search. Rex restores the pane of a
-- search as a shell when the server restarts, and any pane can be renamed. A pane
-- without a program is a search that failed.
local function is_search(block)
  if block.label ~= label then return false end
  local process = rex.block.call(terminal, "process", { block_id = block.block_id })
  return process and (not process.child or process.child.name == "rex-search")
end

local function search(ctx)
  if ctx.server then
    error("rex-search only finds panes on this Mac. Go to a session on it first.", 0)
  end

  -- The shortcut also closes the search that it opened.
  local list = rex.session.list_blocks{}
  for _, block in ipairs(list and list.blocks or {}) do
    if is_search(block) then
      rex.call("block.close", { session_id = ctx.session_id, block_id = block.block_id })
      if block.block_id == ctx.block_id then return end
    end
  end

  local _, err = rex.session.new_layer{
    bounds = { 0.08, 0.08, 0.84, 0.84 },
    focus = true,
    layout = rex.layout.block{
      flavor = terminal .. ".shell",
      label = label,
      options = {
        command = { program },
        shell = "none",
        -- A login takes longer and prints when the last one was.
        login = false,
        env = {
          -- The app to show the pane in. Run from the command line, the action
          -- only has the rex command itself, which is gone by then.
          REX_CLIENT = ctx.origin ~= "api" and ctx.client_id,
          REX_SEARCH_FROM = ctx.block_id,
        },
      },
    },
  }
  if err ~= nil then error(err, 0) end
end

return {
  setup = function(options)
    rex.action{ name = "rex_search", title = "Search Panes…", run = search }
    local key = options and options.key
    if key == nil then key = "shift+cmd+f" end
    if key then rex.bind(key, "rex_search") end
  end,
}
