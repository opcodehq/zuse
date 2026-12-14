"""Install desktop defaults while preserving preferences the user has set."""
import configparser
import os
from pathlib import Path
import shutil


def configure(home=None, assets=None):
    home = Path(home or Path.home())
    assets = Path(assets or Path(__file__).with_name("desktop"))
    config = Path(os.environ.get("XDG_CONFIG_HOME", home / ".config"))
    data = Path(os.environ.get("XDG_DATA_HOME", home / ".local/share"))

    def install(source, target, overwrite=False):
        target.parent.mkdir(parents=True, exist_ok=True)
        if overwrite or not target.exists():
            shutil.copyfile(assets / source, target)

    gtk = config / "gtk-3.0"
    install("gtk.css", gtk / "poof.css", overwrite=True)
    css = gtk / "gtk.css"
    import_style = '@import url("poof.css");\n'
    existing = css.read_text() if css.exists() else ""
    if import_style.strip() not in existing:
        css.write_text(import_style + existing)
    bookmarks = gtk / "bookmarks"
    existing_bookmarks = bookmarks.read_text() if bookmarks.exists() else ""
    workspace = Path(os.environ.get("ZUSE_WORKSPACE_DIR", home / "workspace")).absolute()
    bookmark_uris = {line.split(maxsplit=1)[0] for line in existing_bookmarks.splitlines() if line.strip()}
    shortcuts = [(workspace, "Workspace")]
    for name in ("Documents", "Downloads", "Pictures"):
        folder = home / name
        folder.mkdir(exist_ok=True)
        shortcuts.append((folder, name))
    additions = []
    for folder, name in shortcuts:
        if folder.is_dir() and folder.as_uri() not in bookmark_uris:
            additions.append(f"{folder.as_uri()} {name}\n")
            bookmark_uris.add(folder.as_uri())
    if additions:
        prefix = existing_bookmarks.rstrip("\n") + "\n" if existing_bookmarks else ""
        bookmarks.write_text(prefix + "".join(additions))
    settings = configparser.ConfigParser()
    settings.optionxform = str
    settings.read(gtk / "settings.ini")
    if not settings.has_section("Settings"):
        settings.add_section("Settings")
    for key, value in {
        "gtk-theme-name": "Adwaita-dark", "gtk-icon-theme-name": "Papirus-Dark",
        "gtk-font-name": "Inter 11", "gtk-application-prefer-dark-theme": "true",
        "gtk-enable-animations": "false", "gtk-cursor-theme-name": "Adwaita",
        "gtk-cursor-theme-size": "24",
    }.items():
        if not settings.has_option("Settings", key):
            settings.set("Settings", key, value)
    with (gtk / "settings.ini").open("w") as stream:
        settings.write(stream)
    install("themerc", home / ".themes/Poof/openbox-3/themerc", overwrite=True)
    for icon in assets.glob("*.xbm"):
        install(icon.name, home / ".themes/Poof/openbox-3" / icon.name, overwrite=True)
    openbox = config / "openbox/rc.xml"
    install("openbox.xml", openbox)
    # Upgrade the original generated defaults without rewriting user bindings.
    updated = (assets / "openbox.xml").read_text()
    previous = updated.replace("CIML", "NLIMC").replace("<popupShow>Never", "<popupShow>Nonpixel")
    original = previous
    for current, old in [("BRCorner", "BottomRight"), ("BLCorner", "BottomLeft"),
                         ("TRCorner", "TopRight"), ("TLCorner", "TopLeft")]:
        previous = previous.replace(f'name="{current}"', f'name="{old}"')
    if openbox.read_text() in (original, previous):
        openbox.write_text(updated)
    install("editor.xml", data / "gtksourceview-4/styles/poof-dark.xml", overwrite=True)
    install("editor.xml", data / "gtksourceview-3.0/styles/poof-dark.xml", overwrite=True)
    resources = config / "poof/Xresources"
    install("Xresources", resources, overwrite=True)

    # Apply defaults only. GSettings remembers subsequent user changes.
    from gi.repository import Gio
    source = Gio.SettingsSchemaSource.get_default()
    preferences = {
        "org.xfce.mousepad.preferences.view": {
            "font-name": "Monospace 11", "use-default-monospace-font": False,
            "show-line-numbers": True, "highlight-current-line": True,
            "match-braces": True, "auto-indent": True, "insert-spaces": True,
            "color-scheme": "poof-dark",
        },
        "org.xfce.mousepad.preferences.window": {
            "toolbar-visible": False, "statusbar-visible": True,
            "path-in-title": False,
        },
    }
    for schema_id, values in preferences.items():
        schema = source.lookup(schema_id, True) if source else None
        if not schema:
            continue
        app = Gio.Settings.new(schema_id)
        for key, value in values.items():
            if schema.has_key(key) and app.get_user_value(key) is None:
                setter = app.set_boolean if isinstance(value, bool) else app.set_string
                setter(key, value)
    Gio.Settings.sync()

    # Keep existing view choices when updating the desktop.
    thunar = config / "xfce4/xfconf/xfce-perchannel-xml/thunar.xml"
    if not thunar.exists():
        thunar.parent.mkdir(parents=True, exist_ok=True)
        thunar.write_text('''<?xml version="1.0" encoding="UTF-8"?>
<channel name="thunar" version="1.0">
  <property name="default-view" type="string" value="ThunarIconView"/>
  <property name="last-view" type="string" value="ThunarIconView"/>
  <property name="last-location-bar" type="string" value="ThunarLocationEntry"/>
  <property name="last-separator-position" type="int" value="164"/>
  <property name="last-menubar-visible" type="bool" value="false"/>
  <property name="last-statusbar-visible" type="bool" value="false"/>
  <property name="last-side-pane" type="string" value="ThunarShortcutsPane"/>
  <property name="shortcuts-icon-size" type="string" value="THUNAR_ICON_SIZE_16"/>
  <property name="last-icon-view-zoom-level" type="string" value="THUNAR_ZOOM_LEVEL_75_PERCENT"/>
  <property name="last-details-view-zoom-level" type="string" value="THUNAR_ZOOM_LEVEL_38_PERCENT"/>
</channel>
''')
