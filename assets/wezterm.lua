-- osno2-managed-wezterm-config:v1
local wezterm = require("wezterm")
local mux = wezterm.mux

local shell_pane_id = nil
local shell_abort_notified = false
local osno2_exe = nil

local config = {
    font = wezterm.font("Consolas"),
    font_size = 12.0,
    enable_tab_bar = false,
    exit_behavior = "Close",
    scrollback_lines = 5000,
    initial_cols = 120,
    initial_rows = 32,
    status_update_interval = 1000,
    window_padding = {
        left = 0, right = 0, top = 0, bottom = 0,
    },
    colors = {
        background = "#050505",
    },
}

wezterm.on("gui-startup", function(cmd)
    local status_args = cmd and cmd.args
    if not status_args or #status_args == 0 then
        wezterm.log_error("osno2 status pane command was not provided")
        return
    end

    osno2_exe = status_args[1]
    local tab, shell_pane, window = mux.spawn_window {}
    shell_pane_id = shell_pane:pane_id()
    shell_pane:split {
        direction = "Top",
        size = 10,
        args = status_args,
    }
    shell_pane:activate()
end)

wezterm.on("update-status", function(_window, _pane)
    if shell_abort_notified or not shell_pane_id or not osno2_exe then
        return
    end

    local pane_lookup_ok, shell_pane = pcall(mux.get_pane, shell_pane_id)
    if not pane_lookup_ok or not shell_pane then
        shell_abort_notified = true
        local success, _stdout, stderr = wezterm.run_child_process {
            osno2_exe,
            "--alpha-shell-aborted",
        }
        if not success then
            wezterm.log_error("osno2 could not notify Model that the shell pane exited: " .. stderr)
        end
    end
end)

return config
