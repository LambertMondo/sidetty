"""Contrôleurs de la barre latérale, sans ouvrir de fenêtre ni démarrer de processus."""

import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

try:
    import gi

    gi.require_versions({"Adw": "1", "Gtk": "4.0", "Gdk": "4.0", "Vte": "3.91", "Graphene": "1.0"})
except (ImportError, ValueError):
    raise unittest.SkipTest("GTK, Adwaita et VTE requis")

from sidetty import window
from sidetty.ui.sidebar.git_panel import GitPanel
from sidetty.ui.sidebar.projects_panel import ProjectsPanel


class ProjectsPanelTest(unittest.TestCase):
    def test_height_clamps_without_losing_preference_and_resets_to_natural(self):
        split = Mock()
        split.props = SimpleNamespace(min_position=58, max_position=120, position_set=True)
        scroller = Mock()
        scroller.measure.return_value = (58, 230, -1, -1)
        panel = SimpleNamespace(split=split, scroller=scroller, _height=318, _applying_height=False, _collapsed=False)
        panel._target_height = lambda: ProjectsPanel._target_height(panel)
        panel._apply_height = lambda: ProjectsPanel._apply_height(panel)
        panel._apply_height()
        split.set_position.assert_called_with(120)
        split.get_position.return_value = 120
        ProjectsPanel._position_changed(panel)
        self.assertEqual(panel._height, 318)
        split.props.max_position = 340
        panel._apply_height()
        split.set_position.assert_called_with(318)
        split.get_position.return_value = 290
        ProjectsPanel._position_changed(panel)
        self.assertEqual(panel._height, 290)
        ProjectsPanel.adjust_height(panel, -60)
        split.set_position.assert_called_with(230)
        ProjectsPanel.adjust_height(panel, 0)
        self.assertIsNone(panel._height)
        split.set_position.assert_called_with(230)

    def test_smaller_list_remeasures_only_in_auto_mode(self):
        panel = Mock(rows={}, _height=None)
        ProjectsPanel.refresh_all(panel)
        panel._apply_height.assert_called_once()
        panel._height = 300
        ProjectsPanel.refresh_all(panel)
        panel._apply_height.assert_called_once()

    def test_draft_updates_only_if_unchanged_in_original_project(self):
        project = SimpleNamespace(draft="old")
        panel = Mock(project=project)
        panel._message_text.return_value = "editing"
        self.assertFalse(GitPanel._replace_draft(panel, project, "old", "generated"))
        panel.message.get_buffer.return_value.set_text.assert_not_called()
        panel.project = object()
        self.assertTrue(GitPanel._replace_draft(panel, project, "old", "generated"))
        self.assertEqual(project.draft, "generated")
        self.assertFalse(GitPanel._replace_draft(panel, project, "old", ""))
        panel.message.get_buffer.return_value.set_text.assert_not_called()
        panel.project = project
        panel._message_text.return_value = "generated"
        self.assertTrue(GitPanel._replace_draft(panel, project, "generated", ""))
        panel.message.get_buffer.return_value.set_text.assert_called_once_with("")


class ControllerTest(unittest.TestCase):
    @patch.object(window, "run_async")
    def test_worktree_removal_preserves_terminals_when_git_refuses(self, run_async):
        project = window.Project("/tmp/acme-api-dev")
        project.worktree_of = "/tmp/acme-api"
        view = Mock()
        view.running_processes.return_value = []
        owner = Mock(active=project, projects=[project], views={project.path: view})
        window.SidettyWindow.ask_remove_worktree(owner)
        owner.confirm.call_args.args[-1]()
        run_async.call_args.args[1](None, window.GitError("dirty"))
        owner.show_error.assert_called_once()
        owner._do_remove_project.assert_not_called()
        view.close_all_terminals.assert_not_called()
        view.terminate_all.assert_not_called()

    @patch.object(window, "GLib")
    @patch.object(window, "run_async")
    def test_manual_refresh_preempts_poll_and_old_result_is_ignored(self, run_async, glib):
        project = window.Project("/tmp/acme-api")
        owner = Mock(settings={}, projects=[project])
        ctl = window.GitController(owner)
        project.next_auto_refresh = window.time.monotonic() + 20
        glib.timeout_add.side_effect = [10, 11, 12]
        ctl.request(project, 0, auto=True)
        ctl.request(project, 0)
        glib.source_remove.assert_called_once_with(10)
        glib.timeout_add.assert_called_with(0, ctl._fire, project)
        ctl._fire(project)
        owner.projects = [window.Project(project.path)]
        run_async.call_args.args[1](None, None)
        owner.on_status.assert_not_called()
        self.assertFalse(ctl.inflight)
        ctl.request(owner.projects[0], 0)
        self.assertIn(owner.projects[0], ctl.timers)
        ctl.stop()
        self.assertFalse(ctl._sources)

    @patch.object(window, "GLib")
    @patch.object(window, "run_async")
    def test_agent_timers_stop_and_late_results_are_ignored(self, run_async, glib):
        project = window.Project("/tmp/acme-api")
        owner = Mock(settings={}, projects=[project], active=project)
        glib.timeout_add_seconds.side_effect = [10, 20, 30, 40]
        ctl = window.AgentsController(owner)
        ctl.start()
        ctl.scan()
        ctl.stop()
        run_async.call_args.args[1]({}, None)
        owner.on_agents_scanned.assert_not_called()
        ctl.start()
        ctl.stop()
        self.assertEqual([call.args[0] for call in glib.source_remove.call_args_list], [10, 20, 30, 40])
