-- Every element a phone draws, for the tests of both phone apps. `every-element.json` holds the
-- trees the computer sends for it: as it opens, and after "Dark" is chosen.
local s = ui.state { look = "Light", grid = true, window = 3 }
local days = { "Mon", "Tue", "Wed", "Thu" }
return function()
  return ui.column { gap = 12,
    ui.text { "Approval cards", size = "lg", weight = "semibold" },
    ui.text { "Before and ", ui.span { "after", weight = "bold", color = "accent" }, size = "sm", color = "muted" },
    ui.tabs { options = { "Light", "Dark" }, value = s.look, on_change = function(v) s.look = v end },
    ui.image { asset = s.look == "Light" and "light.png" or "dark.png", alt = "The card in " .. s.look, height = 320 },
    ui.row { gap = 16, justify = "between",
      ui.stat { value = "158 ms", label = "p95 latency", delta = "-8%", tone = "success" },
      ui.stat { value = "99.95%", label = "uptime" },
    },
    ui.chart { type = "bar", height = 160, x = days, unit = "ms",
      series = { { name = "p95", values = { 182, 175, 190, 168 } }, { name = "p50", values = { 92, 88, 95, 84 } } } },
    ui.chart { type = "line", height = 120, x = days, series = { { name = "Errors", values = { 4, 2, 7, 1 }, color = "danger" } } },
    ui.slider { label = "Window", value = s.window, min = 1, max = 7, step = 1, on_change = function(v) s.window = v end },
    ui.row { gap = 12, align = "center",
      ui.toggle { label = "Grid", value = s.grid, on_change = function(v) s.grid = v end },
      ui.button { label = "Reset", primary = true, on_click = function() s.window = 3 end },
    },
    ui.rule {},
    ui.table { columns = { "Day", { label = "p95", align = "end" } }, rows = { { "Mon", 182 }, { "Tue", 175 } } },
    ui.grid { columns = 2, gap = 8, ui.text { "One" }, ui.text { "Two" } },
    ui.canvas { height = 80, draw = function(g, w, h) g:circle(w / 2, h / 2, 10, { fill = "chart2" }) end,
      on_click = function() s.window = 1 end },
    ui.link { label = "Read more", url = "https://example.com" },
    ui.space(4),
  }
end
