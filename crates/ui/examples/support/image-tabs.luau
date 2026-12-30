local s = ui.state { tab = "Card", picked = 0 }

local views = {
  Card = function()
    return ui.image { asset = "card.png", alt = "The card on a dark background" }
  end,
  Light = function()
    return ui.image { asset = "light.png", alt = "The card on a light background" }
  end,
  Pair = function()
    return ui.row { gap = 12,
      ui.image { asset = "chart.png", alt = "Chart" },
      ui.image { asset = "tall.png", alt = "Portrait", height = 300 },
    }
  end,
  Button = function()
    return ui.column { on_click = function() s.picked += 1 end,
      ui.image { asset = "chart.png", alt = "Pick this one", height = 240 },
      ui.text { "Picked " .. s.picked },
    }
  end,
}

return function()
  return ui.column { gap = 12,
    ui.tabs { options = { "Card", "Light", "Pair", "Button" }, value = s.tab, on_change = function(v) s.tab = v end },
    views[s.tab](),
  }
end
