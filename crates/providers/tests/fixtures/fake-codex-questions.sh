#!/bin/sh
# Fake Codex app-server that asks a question. The prompt names the scenario
# and ends with `log=<file>`; every input, turn and interrupt it is sent is
# written there, one line each. Shapes are read in the source of 0.177.3.

emit() { printf '%s\n' "$1"; }
rid() { printf '%s' "$1" | sed 's/.*"id":\([0-9]*\).*/\1/'; }
has() { case "$1" in *"$2"*) return 0 ;; *) return 1 ;; esac; }
ok() { emit "{\"id\":$(rid "$1"),\"result\":$2}"; }
item() { emit "{\"method\":\"item/$1\",\"params\":{\"threadId\":\"th-1\",\"item\":$2}}"; }
say() { item completed "{\"type\":\"agentMessage\",\"id\":\"m-$1\",\"text\":\"$2\"}"; }
ends() { # $1 = status
  emit "{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"th-1\",\"turn\":{\"id\":\"t-$turn\",\"status\":\"$1\"}}}"
}
sleeps() { item started '{"type":"sleep","id":"nap","durationMs":60000}'; }
ask() { # $1 = id, $2 = questions
  question="{\"type\":\"agentMessage\",\"id\":\"$1\",\"text\":\"Which color?\n- Red\n- Blue\",\"phase\":\"final_answer\",\"delivery\":\"async\",\"questions\":$2}"
  item started "$question"
  item completed "$question"
}
color='{"title":"Which color?","options":["Red","Blue"]}'
name='{"title":"Which name?","options":null}'
turn=0
joined=0

while read -r line; do
  case "$line" in
  *'"method":"initialize"'*) ok "$line" '{"userAgent":"fake-codex"}' ;;
  *'"method":"account/read"'*) ok "$line" '{"account":null,"requiresOpenaiAuth":false}' ;;
  *'"method":"config/read"'*) ok "$line" '{"config":{}}' ;;
  *'"method":"thread/start"'*) ok "$line" '{"thread":{"id":"th-1"}}' ;;
  *'"method":"thread/resume"'*)
    # A new process for the same conversation, in the folder of its log.
    turn=1
    log=log
    ok "$line" '{"thread":{"id":"th-1"}}'
    ;;
  *'"method":"turn/interrupt"'*)
    printf 'interrupt\n' >>"$log"
    ok "$line" '{}'
    sleep 0.2
    ends interrupted
    ;;
  *'"method":"turn/steer"'*)
    printf '%s\n' "$line" >>"$log"
    if [ "$scenario" = raced ]; then
      # The turn ended just before the answer got here.
      scenario=over
      emit "{\"id\":$(rid "$line"),\"error\":{\"code\":-32600,\"message\":\"no active turn to steer\"}}"
      ends completed
      continue
    fi
    ok "$line" "{\"turnId\":\"t-$turn\"}"
    joined=$((joined + 1))
    client=$(printf '%s' "$line" | sed 's/.*"clientUserMessageId":"\([^"]*\)".*/\1/')
    item completed "{\"type\":\"userMessage\",\"id\":\"u-$joined\",\"clientId\":\"$client\",\"content\":[]}"
    say "joined-$joined" 'Heard it.'
    ends completed
    ;;
  *'"method":"turn/start"'*)
    turn=$((turn + 1))
    ok "$line" "{\"turn\":{\"id\":\"t-$turn\"}}"
    emit "{\"method\":\"turn/started\",\"params\":{\"threadId\":\"th-1\",\"turn\":{\"id\":\"t-$turn\"}}}"
    if [ "$turn" -gt 1 ]; then
      printf '%s\n' "$line" >>"$log"
      say "$turn" 'Heard it.'
      ends completed
      continue
    fi
    log=$(printf '%s' "$line" | sed 's/.*log=\([^" ]*\)".*/\1/')
    scenario=$(printf '%s' "$line" | sed 's/.*scenario:\([a-z-]*\).*/\1/')
    say hello 'Hello.'
    case "$scenario" in
    plain)
      emit '{"id":900,"method":"item/tool/requestUserInput","params":{"threadId":"th-1","turnId":"t-1","itemId":"ask","questions":[{"id":"color","header":"Color","question":"Which color?","options":[{"label":"Red","description":""},{"label":"Blue","description":""}]}]}}'
      read -r reply
      printf '%s\n' "$reply" >>"$log"
      say plain 'Heard it.'
      ends completed
      continue
      ;;
    command) item started '{"type":"commandExecution","id":"busy","command":"make","processId":"1","status":"inProgress"}' ;;
    tool) item started '{"type":"mcpToolCall","id":"busy","server":"s","tool":"t","arguments":{},"status":"inProgress"}' ;;
    agent)
      spawn='{"type":"subAgentActivity","id":"spawn","kind":"started","agentThreadId":"child-1","agentPath":"/root/alpha"}'
      item started "$spawn"
      item completed "$spawn"
      ;;
    esac
    ask call-1 "[$color,$name]"
    [ "$scenario" != twice ] || ask call-2 "[$name]"
    case "$scenario" in
    ends | twice)
      say after 'Tell me when you are ready.'
      ends completed
      ;;
    empty)
      say after ''
      ends completed
      ;;
    sleeps | command | tool | agent) sleeps ;;
    lingers)
      # Works on for a moment, and ends its turn by itself.
      sleep 0.6
      say after 'Tell me when you are ready.'
      ends completed
      ;;
    works | raced) ;;
    esac
    ;;
  *'"id":'*) emit "{\"id\":$(rid "$line"),\"error\":{\"code\":-32601,\"message\":\"method not found\"}}" ;;
  esac
done
