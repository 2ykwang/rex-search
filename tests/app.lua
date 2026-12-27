-- Stands in for the Rex app: presses the shortcut in a session, which can be on
-- another host, and prints which pane it is asked to show. It refuses when Remote
-- Control is off.
assert(rex.call("client.keymap", { actions = { { name = "session.select", title = "Go to Session" } } }))

rex.on("client_perform_requested", function(ctx, event)
  print(event.action, event.args.session_id, event.args.window_id)
  local reply = { call_id = event.call_id }
  if rex.args.remote_control then
    reply.result = { ok = true }
  else
    reply.error = { code = "refused", message = "Turn on Remote Control." }
  end
  assert(rex.call("client.reply", reply))
end)

local session, host = rex.args.session, rex.args.host
assert(rex.call("session.attach", { session_id = session }))
assert(rex.call("client.action", {
  action = "rex_search",
  session_id = session,
  origin = "key",
  server = host,
  servers = host and { { name = host, id = host } },
}))
