"""The supervisor's half of the computer control contract: reading a command.

The definition is crates/protocol/src/computer_control.rs. Both sides read the
same examples in crates/protocol/fixtures/computer-control/v1. Nothing loads
this file yet: the supervisor gets these commands in phase 4 of
internal-docs/foundation/one-computer-controller.md.
"""
import re

VERSION = 1
STEP_ID = re.compile(r'[A-Za-z0-9_-]{1,128}')
SHA256 = re.compile(r'[0-9a-f]{64}')
TRIGGERS = frozenset(('cannot-exec', 'launcher-refused', 'exited-before-proof', 'no-proof-in-time'))
MAX_PROOF_WITHIN_MS = 600_000
MAX_ATTEMPTS = 10
FIELDS = {'version', 'generation', 'epoch', 'stepId', 'command'}
U32 = 2**32 - 1


class Refused(ValueError):
    """A frame this supervisor does not accept. The text is a stable code."""


def require(value, code):
    if not value:
        raise Refused('computer_control_' + code)


def whole(value, low, high):
    # bool is an int in Python and not a number in the contract.
    return type(value) is int and low <= value <= high


def release(value):
    return isinstance(value, str) and SHA256.fullmatch(value) is not None


def parse_command(frame):
    """Returns the frame unchanged, or raises Refused with the code."""
    require(isinstance(frame, dict) and whole(frame.get('version'), 0, 2**64 - 1), 'frame_invalid')
    require(frame['version'] == VERSION, 'version_unsupported')
    require(set(frame) == FIELDS, 'frame_invalid')
    require(whole(frame['generation'], 1, 2**53) and whole(frame['epoch'], 1, 2**53), 'fence_invalid')
    require(isinstance(frame['stepId'], str) and STEP_ID.fullmatch(frame['stepId']), 'step_id_invalid')
    command = frame['command']
    require(isinstance(command, dict), 'command_invalid')
    action = command.get('action')
    if action == 'start':
        require(set(command) == {'action', 'sha256', 'restartIfKilled'} and release(command['sha256']), 'command_invalid')
        restart = command['restartIfKilled']
        require(isinstance(restart, dict) and set(restart) == {'times', 'withinMs'}
                and whole(restart['times'], 0, MAX_ATTEMPTS) and whole(restart['withinMs'], 1, U32), 'command_invalid')
    elif action == 'stop':
        require(set(command) == {'action', 'full'} and type(command['full']) is bool, 'command_invalid')
    elif action == 'restore':
        require(set(command) == {'action', 'to'} and release(command['to']), 'command_invalid')
    elif action == 'swap':
        require(set(command) == {'action', 'to', 'order'} and release(command['to'])
                and isinstance(command['order'], dict), 'command_invalid')
        order = command['order']
        require(set(order) == {'previous', 'proofWithinMs', 'exitsBeforeProof', 'restoreOn'}
                and release(order['previous']) and order['previous'] != command['to']
                and whole(order['proofWithinMs'], 1, MAX_PROOF_WITHIN_MS)
                and whole(order['exitsBeforeProof'], 1, MAX_ATTEMPTS)
                and isinstance(order['restoreOn'], list) and order['restoreOn']
                and all(isinstance(item, str) and item in TRIGGERS for item in order['restoreOn']), 'order_invalid')
    else:
        require(False, 'command_invalid')
    return frame
