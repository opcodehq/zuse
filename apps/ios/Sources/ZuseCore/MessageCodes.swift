import Foundation

/// Why a message waits, failed or was refused: the codes of
/// crates/message-trace/fixtures/codes.json and what each says. A test holds this table to that
/// file.
public enum MessageCodes {
  public static let texts: [String: String] = [
    "computer-asleep": "Waiting for the computer to wake.",
    "computer-waking": "The computer is waking.",
    "computer-starting": "The computer is starting.",
    "computer-updating": "The computer is updating.",
    "agent-updating": "The agent is updating.",
    "computer-restarting": "The computer is restarting.",
    "computer-recreating": "The computer is being rebuilt.",
    "turn-running": "Waiting for the current turn to end.",
    "earlier-message": "Waiting for an earlier message.",
    "paused-by-person": "The queue is paused.",
    "being-edited": "The message is being edited.",
    "moving-to-another-computer": "The chat is moving to another computer.",
    "computer-needs-attention": "The computer could not start and needs attention.",
    "plan-or-credits-needed": "A plan or more credits are needed to run this.",
    "sender-access-changed": "Your access to this workspace changed.",
    "invalid": "The message could not be read by the server.",
    "not-allowed": "You are not allowed to send to this chat.",
    "conversation-unavailable": "This chat is no longer available.",
    "model-not-offered": "The chosen model is not available on this computer.",
    "agent-not-connected": "The agent is not connected. Connect it and send again.",
    "file-missing": "An attached file is no longer available. Attach it again.",
    "message-changed": "The message changed elsewhere. Check it and try again.",
    "runtime-process-lost": "The computer stopped while working on this.",
    "runtime-execution-replaced": "The computer restarted while working on this.",
    "runtime_lost": "The computer was lost while working on this.",
    "stalled": "The agent stopped responding.",
    "stopped": "Stop was pressed before the agent read it.",
    "harness_crash": "The agent stopped unexpectedly.",
    "launch_asset_released": "The files of this message are no longer stored. Send it again with its files.",
    "cloud_computer_recreate_required": "This computer is too old to bring back. Create a new computer to continue.",
    "upload-failed": "A file could not be uploaded.",
    "upload-expired": "The upload took too long and has to start again.",
    "no-answer": "The server has not answered yet. Still sending.",
    "signed-out": "You are signed out. Sign in to send this.",
    "settings-kept": "That model isn't available. This message ran on the chat's current one.",
  ]
  /// The codes of class `waiting`: what passes by itself. Any other held reason, known or
  /// not, is shown with its code.
  public static let waiting: Set<String> = [
    "computer-asleep", "computer-waking", "computer-starting", "computer-updating", "agent-updating", "computer-restarting", "computer-recreating", "turn-running", "earlier-message", "moving-to-another-computer",
  ]
  /// Said under a message that ran on the chat's own settings, whatever word its record gives.
  /// Nothing failed: no code and no reference go with it.
  public static let settingsKept = texts["settings-kept"]!
  /// What an open chat says once it was deleted; about no message, so with no reference.
  public static let chatGone = texts["conversation-unavailable"]! + " (conversation-unavailable)"
  public static func text(_ code: String) -> String { texts[code] ?? "Something went wrong" }
  /// What to quote when asking about a message: its code and its reference.
  public static func reference(_ code: String?, of messageID: String) -> String {
    (code.map { "(\($0)) " } ?? "") + "Reference: " + CloudMessages.reference(of: messageID)
  }
}
