#!/usr/bin/env python3
"""Desktop defaults are repeatable and preserve explicit user preferences.

Run with the guest's system Python (python3-gi installed).
"""
import configparser
from contextlib import chdir
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

os.environ["GSETTINGS_BACKEND"] = "memory"
ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("desktop_style", ROOT / "guest/desktop_style.py")
style = importlib.util.module_from_spec(spec)
spec.loader.exec_module(style)


class DesktopStyleTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.home = Path(self.temp.name)
        self.config = self.home / ".config"
        self.data = self.home / ".local/share"
        self.env = patch.dict(os.environ, {
            "XDG_CONFIG_HOME": str(self.config), "XDG_DATA_HOME": str(self.data),
            "ZUSE_WORKSPACE_DIR": str(self.home / "workspace"),
        })
        self.env.start()
        self.addCleanup(self.env.stop)

    def configure(self):
        style.configure(self.home)

    def test_installs_a_coherent_theme_and_valid_window_and_editor_configs(self):
        self.configure()
        config = configparser.ConfigParser()
        config.read(self.config / "gtk-3.0/settings.ini")
        self.assertEqual(config["Settings"]["gtk-theme-name"], "Adwaita-dark")
        for file in [self.config / "openbox/rc.xml",
                     self.config / "xfce4/xfconf/xfce-perchannel-xml/thunar.xml",
                     self.data / "gtksourceview-4/styles/poof-dark.xml"]:
            ET.parse(file)
        from gi.repository import Gio
        editor = Gio.Settings.new("org.xfce.mousepad.preferences.view")
        self.assertTrue(editor.get_boolean("show-line-numbers"))
        self.assertEqual(editor.get_string("color-scheme"), "poof-dark")

    def test_repeated_start_does_not_duplicate_styles_or_bookmarks(self):
        (self.home / "workspace").mkdir()
        self.configure()
        css = self.config / "gtk-3.0/gtk.css"
        bookmarks = self.config / "gtk-3.0/bookmarks"
        first = (css.read_bytes(), bookmarks.read_bytes())
        self.configure()
        self.assertEqual(first, (css.read_bytes(), bookmarks.read_bytes()))

    def test_similar_bookmark_uri_does_not_hide_the_workspace(self):
        workspace = self.home / "workspace"
        workspace.mkdir()
        gtk = self.config / "gtk-3.0"
        gtk.mkdir(parents=True)
        previous = workspace.as_uri() + "-old Old workspace\n"
        (gtk / "bookmarks").write_text(previous)
        self.configure()
        self.assertEqual((gtk / "bookmarks").read_text(), previous + workspace.as_uri() + " Workspace\n")

    def test_exact_bookmark_keeps_its_custom_label_and_formatting(self):
        workspace = self.home / "workspace"
        workspace.mkdir()
        gtk = self.config / "gtk-3.0"
        gtk.mkdir(parents=True)
        previous = workspace.as_uri() + " My project"
        (gtk / "bookmarks").write_text(previous)
        self.configure()
        self.assertEqual((gtk / "bookmarks").read_text(), previous)

    def test_relative_workspace_path_is_bookmarked_without_breaking_startup(self):
        workspace = self.home / "project with spaces"
        workspace.mkdir()
        with chdir(self.home), patch.dict(os.environ, {"ZUSE_WORKSPACE_DIR": "project with spaces"}):
            self.configure()
        self.assertEqual((self.config / "gtk-3.0/bookmarks").read_text(), workspace.as_uri() + " Workspace\n")

    def test_upgrades_only_the_original_generated_corner_bindings(self):
        target = self.config / "openbox/rc.xml"
        target.parent.mkdir(parents=True)
        updated = (ROOT / "guest/desktop/openbox.xml").read_text()
        previous = updated
        for current, old in [("BRCorner", "BottomRight"), ("BLCorner", "BottomLeft"),
                             ("TRCorner", "TopRight"), ("TLCorner", "TopLeft")]:
            previous = previous.replace(f'name="{current}"', f'name="{old}"')
        target.write_text(previous)
        self.configure()
        self.assertEqual(target.read_text(), updated)

    def test_keeps_custom_settings_window_bindings_and_file_manager_preferences(self):
        gtk = self.config / "gtk-3.0"
        gtk.mkdir(parents=True)
        (gtk / "settings.ini").write_text("[Settings]\ngtk-font-name=Custom 14\n")
        (gtk / "gtk.css").write_text("label { color: red; }\n")
        openbox = self.config / "openbox/rc.xml"
        thunar = self.config / "xfce4/xfconf/xfce-perchannel-xml/thunar.xml"
        for path in [openbox, thunar]:
            path.parent.mkdir(parents=True)
            path.write_text("existing preferences\n")
        from gi.repository import Gio
        editor = Gio.Settings.new("org.xfce.mousepad.preferences.view")
        editor.set_boolean("show-line-numbers", False)
        try:
            self.configure()
            config = configparser.ConfigParser()
            config.read(gtk / "settings.ini")
            self.assertEqual(config["Settings"]["gtk-font-name"], "Custom 14")
            self.assertIn("label { color: red; }", (gtk / "gtk.css").read_text())
            for path in [openbox, thunar]:
                self.assertEqual(path.read_text(), "existing preferences\n")
            self.assertFalse(editor.get_boolean("show-line-numbers"))
        finally:
            editor.reset("show-line-numbers")


if __name__ == "__main__":
    unittest.main()
