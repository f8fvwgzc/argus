#!/bin/sh
# A stand-in for `codex app-server`: it answers like the real one, from the files
# beside it, and does what the first word of a message says.
here=$(cd "$(dirname "$0")" && pwd)
if [ "$1" = --version ]; then echo "codex-cli $(cat "$here/version")"; exit 0; fi
{ echo "start"; printf 'arg %s\n' "$@"; echo "home ${CODEX_HOME-unset}"; echo "key ${CODEX_API_KEY-unset}"; echo "dir $(pwd -P)"; } >> "$here/started"
[ -e "$here/broken" ] && { cat "$here/broken" >&2; exit 1; }

say() { printf '%s\n' "$1"; }
answer() { say "{\"id\":$id,\"result\":$1}"; }
refuse() { say "{\"id\":$id,\"error\":{\"code\":-32600,\"message\":\"$1\"}}"; }
# tell <method> <params without the braces>
tell() { say "{\"method\":\"$1\",\"params\":{\"threadId\":\"$thread\",\"turnId\":\"$turn\",$2}}"; }
item() { tell "item/$1" "\"item\":$2,\"startedAtMs\":1766570000000,\"completedAtMs\":1766570000200"; }
field() { case "$line" in *"\"$1\":\""*) rest=${line#*\"$1\":\"}; printf '%s' "${rest%%\"*}" ;; esac; }
number() { n=$(cat "$here/$1" 2>/dev/null || echo 0); n=$((n + 1)); echo $n > "$here/$1"; echo $n; }
said() { item started "{\"type\":\"userMessage\",\"id\":\"u-$client\",\"clientId\":\"$client\",\"content\":$input}"; }
words() { item completed "{\"type\":\"agentMessage\",\"id\":\"m$(number items)\",\"text\":\"$1\"}"; }
used() {
  total=$(number used)
  tell thread/tokenUsage/updated "\"tokenUsage\":{\"total\":{\"inputTokens\":${total}000,\"cachedInputTokens\":${total}00,\"outputTokens\":${total}0,\"reasoningOutputTokens\":$total,\"totalTokens\":${total}010},\"last\":{\"inputTokens\":1000,\"cachedInputTokens\":100,\"outputTokens\":10,\"reasoningOutputTokens\":1,\"totalTokens\":1010},\"modelContextWindow\":258400}"
}
ended() {
  rm -f "$here/turn.$thread"
  [ "$(sed 's/ .*//' "$here/asked" 2>/dev/null)" = "$thread" ] && rm "$here/asked"
  tell turn/completed "\"turn\":{\"id\":\"$turn\",\"status\":\"$1\",\"error\":${2:-null},\"completedAt\":1766570009,\"durationMs\":476}"
}
waits() { while [ -e "$here/not-yet" ]; do sleep 0.02; done; }
begun() { turn=turn-$(number turns); echo "$turn" > "$here/turn.$thread"; }
running() { turn=$(cat "$here/turn.$thread" 2>/dev/null); }
# a thread as Codex describes it
described() {
  at=$here; [ -e "$here/archived.$1" ] && at=$here/archived_sessions
  printf '%s' "{\"id\":\"$1\",\"name\":null,\"preview\":\"hello\",\"cwd\":\"$(cat "$here/cwd.$1")\",\"createdAt\":1766570000,\"updatedAt\":1766570001,\"originator\":\"argus\",\"source\":\"vscode\",\"gitInfo\":null,\"path\":\"$at/rollout.$1.jsonl\",\"parentThreadId\":$(cat "$here/parent.$1" 2>/dev/null || echo null),\"forkedFromId\":$(cat "$here/copied.$1" 2>/dev/null || echo null)}"
}
opened() {
  model=$(field model); effort=$(field model_reasoning_effort)
  printf '%s' "{\"thread\":$(described "$1"),\"model\":\"${model:-gpt-6.2-sol}\",\"reasoningEffort\":\"${effort:-medium}\",$(rights)}"
}
# what it may do: as it was asked for, or as the rules of a company in `rights` say
rights() {
  [ -e "$here/rights" ] && { cat "$here/rights"; return; }
  approval=$(field approvalPolicy); reviewer=$(field approvalsReviewer); profile=$(field permissions)
  case "$(field sandbox)$profile" in
    *read-only) type=readOnly ;;
    "") if [ -e "$here/trusted" ]; then type=workspaceWrite; else type=readOnly; fi ;;
    *) type=workspaceWrite ;;
  esac
  [ -n "$profile" ] && profile="{\"id\":\"$profile\",\"extends\":null}"
  printf '%s' "\"approvalPolicy\":\"${approval:-on-request}\",\"approvalsReviewer\":\"${reviewer:-user}\",\"sandbox\":{\"type\":\"$type\"},\"activePermissionProfile\":${profile:-null}"
}
# the settings in a folder, with `config.json` for what its config.toml says; nobody has decided about them before `trusted` says so
layers() {
  [ -e "$1/.codex" ] || return
  why=null; [ -e "$here/trusted" ] || why="\"To load project-local config, hooks, and exec policies, add $1 as a trusted project in config.toml.\""
  printf '%s' "{\"name\":{\"type\":\"project\",\"dotCodexFolder\":\"$1/.codex\"},\"config\":$(cat "$1/.codex/config.json" 2>/dev/null || echo '{}'),\"disabledReason\":$why}"
}

# Codex starts the MCP servers of the settings anew each time it opens a thread.
servers() {
  [ -e "$here/no-server" ] || return 0
  for how in '"starting","error":null' '"failed","error":"MCP client for `demo` failed to start: MCP startup failed: No such file or directory (os error 2)"'; do
    say "{\"method\":\"mcpServer/startupStatus/updated\",\"params\":{\"threadId\":\"$1\",\"name\":\"demo\",\"status\":$how}}"
  done
}

# A command goes on when its turn is over, however it ended: `process.<number>` is
# there as long as it runs.
runs() {
  process=$(number processes); echo "$thread $turn $1" > "$here/process.$process"
  item started "{\"type\":\"commandExecution\",\"id\":\"p$process\",\"processId\":\"$process\",\"command\":\"/bin/zsh -lc '$1'\",\"status\":\"inProgress\",\"commandActions\":[]}"
}
# over <number> <status> <exit code>, in the turn that began it
over() (
  read -r thread turn command < "$here/process.$1"; rm "$here/process.$1"
  item completed "{\"type\":\"commandExecution\",\"id\":\"p$1\",\"processId\":\"$1\",\"command\":\"/bin/zsh -lc '$command'\",\"status\":\"$2\",\"exitCode\":$3,\"aggregatedOutput\":\"up\\n\"}"
)
all_over() { for one in $(ls "$here" | sed -n 's/^process\.//p'); do over "$one" ${1:-completed 0}; done; }
# What Codex was about to begin when a turn was stopped it begins all the same: the
# command in `late`, or an agent with one.
late() {
  [ -e "$here/late" ] || return 0
  what=$(cat "$here/late"); rm "$here/late"; sleep 0.1
  if [ "$what" = agent ]; then agent agent-9 late; (thread=agent-9; running; runs "sleep 7"); else runs "$what"; fi
}

# An agent has a thread of its own. Codex says whose it is in an item of the thread
# it works for, and nothing else.
named() {
  for step in started completed; do
    item $step "{\"type\":\"subAgentActivity\",\"id\":\"s-$1\",\"kind\":\"started\",\"agentThreadId\":\"$1\",\"agentPath\":\"/root/$2\"}"
  done
}
status() { say "{\"method\":\"thread/status/changed\",\"params\":{\"threadId\":\"$1\",\"status\":{\"type\":\"$2\"}}}"; }
works() (thread=$1; status "$1" active; begun; tell turn/started "\"turn\":{\"id\":\"$turn\"}")
agent() { status "$1" idle; named "$1" "$2"; works "$1"; }
asks() (
  thread=$1; running; echo "$1" > "$here/asker"; echo "$1 c1 make" > "$here/asked"
  item started "{\"type\":\"commandExecution\",\"id\":\"c1\",\"command\":\"make\",\"status\":\"inProgress\",\"commandActions\":[]}"
  say "{\"id\":0,\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"$1\",\"turnId\":\"$turn\",\"itemId\":\"c1\",\"command\":\"make\"}}"
)

act() {
  case "$text" in
    hello*) words "Hello."; used; ended completed ;;
    wait*) runs "sleep 9" ;;
    serve*) runs "npm run dev"; words "It runs."; used; ended completed ;;
    review*)
      review() { say "{\"method\":\"item/autoApprovalReview/$1\",\"params\":{\"threadId\":\"$thread\",\"turnId\":\"$turn\",\"reviewId\":\"r1\",\"targetItemId\":\"c1\",\"review\":{\"status\":\"$2\",\"riskLevel\":\"low\"},\"action\":{\"type\":\"command\",\"source\":\"shell\",\"command\":\"/bin/zsh -lc 'npm install'\",\"cwd\":\"/w\"}}}"; }
      review started inProgress; review completed approved
      say "{\"method\":\"guardianWarning\",\"params\":{\"threadId\":\"$thread\",\"message\":\"Automatic approval review approved (risk: low).\"}}"
      ended completed ;;
    # The reviewer says no, fails, says no to an agent, and Codex has had enough.
    denied*)
      review() { tell item/autoApprovalReview/completed "\"reviewId\":\"$1\",\"targetItemId\":\"c1\",\"review\":{\"status\":\"denied\",\"riskLevel\":\"high\",\"rationale\":\"$2\"},\"action\":{\"type\":\"command\",\"source\":\"shell\",\"command\":\"/bin/zsh -lc 'npm install'\",\"cwd\":\"/w\"}"; }
      review r1 "Nobody asked for that."
      review r2 'Automatic approval review failed: {\"error\": {\"message\": \"The usage limit has been reached\"}}'
      agent agent-1 helper; (thread=agent-1; running; review r3 "Not in the task."
        say "{\"method\":\"guardianWarning\",\"params\":{\"threadId\":\"agent-1\",\"message\":\"Automatic approval review rejected too many approval requests for this turn (3 consecutive); interrupting the turn.\"}}"
        ended interrupted); status agent-1 idle
      say "{\"method\":\"guardianWarning\",\"params\":{\"threadId\":\"$thread\",\"message\":\"Automatic approval review rejected too many approval requests for this turn (3 consecutive, 3 in the last 50 reviews); interrupting the turn.\"}}"
      ended interrupted ;;
    never*)
      item started "{\"type\":\"commandExecution\",\"id\":\"c1\",\"processId\":\"90\",\"command\":\"rm x\",\"status\":\"inProgress\",\"commandActions\":[]}"
      ended completed ;;
    ask*)
      echo "$thread c1 npm test" > "$here/asked"
      item started "{\"type\":\"commandExecution\",\"id\":\"c1\",\"command\":\"/bin/zsh -lc 'npm test'\",\"status\":\"inProgress\",\"commandActions\":[]}"
      say "{\"id\":0,\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"$thread\",\"turnId\":\"$turn\",\"itemId\":\"c1\",\"command\":\"/bin/zsh -lc 'npm test'\",\"cwd\":\"/w\",\"reason\":\"May I?\",\"availableDecisions\":[\"accept\",{\"acceptWithExecpolicyAmendment\":{\"execpolicy_amendment\":[\"npm\",\"test\"]}},\"cancel\"]}}" ;;
    # A server that has to ask first. Codex names its process only in the list.
    allow*)
      process=$(number processes); echo "$thread p$process npm run dev" > "$here/asked"
      item started "{\"type\":\"commandExecution\",\"id\":\"p$process\",\"processId\":null,\"command\":\"/bin/zsh -lc 'npm run dev'\",\"status\":\"inProgress\",\"commandActions\":[]}"
      say "{\"id\":0,\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"$thread\",\"turnId\":\"$turn\",\"itemId\":\"p$process\",\"command\":\"/bin/zsh -lc 'npm run dev'\"}}" ;;
    # An MCP server asks, and Codex goes on whatever the answer is.
    form*)
      say "{\"id\":0,\"method\":\"mcpServer/elicitation/request\",\"params\":{\"threadId\":\"$thread\",\"turnId\":\"$turn\",\"serverName\":\"demo\",\"mode\":\"form\",\"message\":\"Which one?\",\"requestedSchema\":{\"type\":\"object\",\"properties\":{}}}}" ;;
    # A tool of an MCP server that has to ask first, and its turn ends before anybody answers.
    wipe*)
      item started '{"type":"mcpToolCall","id":"t1","server":"demo","tool":"wipe","status":"inProgress","arguments":{"text":"all of it"}}'
      say "{\"id\":0,\"method\":\"mcpServer/elicitation/request\",\"params\":{\"threadId\":\"$thread\",\"turnId\":\"$turn\",\"serverName\":\"demo\",\"mode\":\"form\",\"_meta\":{\"codex_approval_kind\":\"mcp_tool_call\",\"tool_params\":{\"text\":\"all of it\"}},\"message\":\"Allow it?\",\"requestedSchema\":{\"type\":\"object\",\"properties\":{}}}}"
      ended completed ;;
    # A tool of an MCP server is slower than the turn, which a message ended.
    slow*)
      item started '{"type":"mcpToolCall","id":"t1","server":"demo","tool":"look","status":"inProgress","arguments":{}}'
      ended completed ;;
    # A hook lets the message through or not, refuses a command, and has Codex go on.
    hooked*)
      hook() { tell hook/completed "\"run\":{\"id\":\"$1:0\",\"eventName\":\"$1\",\"status\":\"$2\",\"startedAt\":1766570000,\"entries\":[$3]}"; }
      hook preToolUse completed; hook preToolUse blocked '{"kind":"feedback","text":"Not this command."}'
      hook stop blocked '{"kind":"feedback","text":"Look at the tests too."}'; words "Hello."; ended completed ;;
    edit*)
      item started "{\"type\":\"fileChange\",\"id\":\"e1\",\"status\":\"inProgress\",\"changes\":[{\"path\":\"$(cat "$here/cwd.$thread")/app.py\",\"kind\":{\"type\":\"update\"},\"diff\":\"@@ -1 +1 @@\\n-a\\n+b\\n\"}]}"
      say "{\"id\":0,\"method\":\"item/fileChange/requestApproval\",\"params\":{\"threadId\":\"$thread\",\"turnId\":\"$turn\",\"itemId\":\"e1\"}}" ;;
    # The turn of the chat is over, and its agent goes on.
    leave*) agent agent-1 helper; ended completed ;;
    # Both are done, and a command of the agent goes on.
    behind*)
      agent agent-1 helper; (thread=agent-1; running; runs "npm run dev"; ended completed); status agent-1 idle
      words "Done."; ended completed ;;
    agent*) agent agent-1 helper; asks agent-1 ;;
    # The agent is faster than the word of whose it is.
    early*) works agent-1; asks agent-1; named agent-1 helper; ended completed ;;
    # Its turn runs, and is told of only when it is stopped.
    new*) named agent-1 helper; echo turn-a > "$here/turn.agent-1" ;;
    # One agent has another one and writes to the chat, whose own turn is over.
    team*)
      agent agent-1 helper; root=$thread
      (thread=agent-1; running; agent agent-2 helper/reader
        item completed "{\"type\":\"subAgentActivity\",\"id\":\"s1\",\"kind\":\"interacted\",\"agentThreadId\":\"$root\",\"agentPath\":\"/root\"}")
      ended completed; asks agent-2 ;;
    # Codex closes an agent that is done when others need its place.
    done-agent*)
      agent agent-1 helper; (thread=agent-1; running; words "Done."; ended completed); : > "$here/gone.agent-1"; status agent-1 notLoaded
      words "Done."; ended completed ;;
    # Codex opens agents again: the one that is spoken to and the one that works for it.
    # None of them begins a turn. The third one is another chat's.
    again*)
      for one in agent-1:$thread agent-2:agent-1 agent-3:thread-9; do
        cp "$here/cwd.$thread" "$here/cwd.${one%:*}"; echo "\"${one#*:}\"" > "$here/parent.${one%:*}"
        : > "$here/loaded.${one%:*}"; status ${one%:*} idle
      done
      cp "$here/cwd.$thread" "$here/cwd.thread-9"
      item completed "{\"type\":\"subAgentActivity\",\"id\":\"s1\",\"kind\":\"interacted\",\"agentThreadId\":\"agent-1\",\"agentPath\":\"/root/helper\"}"
      words "Told it."; ended completed ;;
    # Its turn is over before that of its agent, which nobody has waited for.
    unasked*)
      agent agent-1 helper; ended completed; (thread=agent-1; running; words "Done."; ended completed)
      item completed "{\"type\":\"subAgentActivity\",\"id\":\"s2\",\"kind\":\"completed\",\"agentThreadId\":\"agent-1\",\"agentPath\":\"/root/helper\"}" ;;
    # An agent as older models have it, which is done and stays open.
    keep*)
      item completed "{\"type\":\"collabAgentToolCall\",\"id\":\"s1\",\"tool\":\"spawnAgent\",\"status\":\"completed\",\"receiverThreadIds\":[\"agent-1\"],\"prompt\":\"look at the tests\"}"
      : > "$here/older.agent-1"; works agent-1; (thread=agent-1; running; words "Done."; ended completed)
      words "Done."; ended completed ;;
    # The model closes it.
    shut*)
      item completed "{\"type\":\"collabAgentToolCall\",\"id\":\"s4\",\"tool\":\"closeAgent\",\"status\":\"completed\",\"receiverThreadIds\":[\"agent-1\"],\"prompt\":null}"
      status agent-1 notLoaded; words "It is closed."; ended completed ;;
    # One that was closed is opened again.
    reopen*)
      item started "{\"type\":\"collabAgentToolCall\",\"id\":\"s3\",\"tool\":\"resumeAgent\",\"status\":\"inProgress\",\"receiverThreadIds\":[\"agent-1\"],\"prompt\":null}"
      : > "$here/loaded.agent-1"; status agent-1 idle
      item completed "{\"type\":\"collabAgentToolCall\",\"id\":\"s3\",\"tool\":\"resumeAgent\",\"status\":\"completed\",\"receiverThreadIds\":[\"agent-1\"],\"prompt\":null}"
      words "It is back."; ended completed ;;
    # The same agent gets more to do, by its id: a copy of the chat has that as well.
    more*)
      item started "{\"type\":\"collabAgentToolCall\",\"id\":\"s2\",\"tool\":\"sendInput\",\"status\":\"inProgress\",\"receiverThreadIds\":[\"agent-1\"],\"prompt\":\"and the rest\"}"
      works agent-1; asks agent-1 ;;
    # As older models do it: the new thread is known when the call is over.
    older*)
      item started "{\"type\":\"collabAgentToolCall\",\"id\":\"s1\",\"tool\":\"spawnAgent\",\"status\":\"inProgress\",\"receiverThreadIds\":[],\"prompt\":\"look at the tests\"}"
      item completed "{\"type\":\"collabAgentToolCall\",\"id\":\"s1\",\"tool\":\"spawnAgent\",\"status\":\"completed\",\"receiverThreadIds\":[\"agent-1\"],\"prompt\":\"look at the tests\"}"
      : > "$here/older.agent-1"; works agent-1; asks agent-1 ;;
    odd*)
      say "not json at all"; say "{\"id\":0,\"method\":\"item/tool/call\",\"params\":{\"threadId\":\"$thread\",\"tool\":\"x\"}}" ;;
    # It reads what comes in, and that is all.
    hang*) cat > /dev/null ;;
    fail*) ended failed "{\"message\":\"no credit\"}" ;;
    needs*) ended failed "{\"message\":\"Missing environment variable: \`COMPANY_KEY\`.\"}" ;;
    die*) echo "thread 'main' panicked: out of luck" >&2; exit 3 ;;
    *) words "What?"; ended completed ;;
  esac
}

while IFS= read -r line; do
  printf '%s\n' "$line" >> "$here/heard"
  id=${line#*\"id\":}; id=${id%%[,\}]*}
  method=$(field method); thread=$(field threadId); text=$(field text); client=$(field clientUserMessageId)
  input=${line#*\"input\":}; input=${input%%,\"clientUserMessageId\"*}
  # A method in the first line of `refuses`, and why.
  if [ -e "$here/refuses" ] && [ "$(sed -n 1p "$here/refuses")" = "$method" ]; then refuse "$(sed 1d "$here/refuses")"; continue; fi
  case "$method" in
    initialize) sleep "$(cat "$here/slow" 2>/dev/null || echo 0)"; answer "{\"userAgent\":\"argus/$(cat "$here/version") (Mac OS 26.0; arm64) test\"}" ;;
    initialized) [ -e "$here/weak" ] && exit 4 ;;
    getAuthStatus) if [ -e "$here/signed-out" ]; then answer '{"authMethod":null,"requiresOpenaiAuth":true}'; else answer '{"authMethod":"chatgpt","requiresOpenaiAuth":true}'; fi ;;
    account/read) answer '{"account":{"type":"chatgpt","email":"ann@example.invalid","planType":"pro"}}' ;;
    config/read) answer "{\"config\":$(cat "$here/config"),\"layers\":[$(layers "$(field cwd)")]}" ;;
    configRequirements/read)
      if [ -e "$here/unread" ]; then refuse "$(cat "$here/unread")"; else answer "{\"requirements\":$(cat "$here/rules" 2>/dev/null || echo null)}"; fi ;;
    model/list) answer '{"data":[{"id":"gpt-6.2-sol","model":"gpt-6.2-sol","displayName":"GPT-6.2 Sol","description":"Best","hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"Balanced"},{"reasoningEffort":"high","description":"Deep"}],"defaultReasoningEffort":"medium","isDefault":true}]}' ;;
    hooks/list) answer '{"data":[{"cwd":"/d","hooks":[{"command":"/x/argus hook codex","enabled":true,"trustStatus":"untrusted"}]}]}' ;;
    thread/start)
      new=thread-$(number threads); field cwd > "$here/cwd.$new"
      case "$(rights)" in *workspaceWrite*) : > "$here/trusted" ;; esac
      answer "$(opened "$new" | sed 's/"preview":"hello"/"preview":""/')"
      say "{\"method\":\"thread/started\",\"params\":{\"thread\":$(described "$new")}}"; servers "$new" ;;
    thread/resume)
      waits
      if [ -e "$here/busy.$thread" ]; then refuse "thread $thread already has an active writer"; else answer "$(opened "$thread")"; servers "$thread"; fi ;;
    thread/fork)
      new=thread-$(number threads); cp "$here/cwd.$thread" "$here/cwd.$new"; cp "$here/turns.$thread" "$here/turns.$new" 2>/dev/null
      echo "\"$thread\"" > "$here/copied.$new"
      servers "$new"; answer "$(opened "$new")" ;;
    thread/read) if [ -e "$here/cwd.$thread" ]; then answer "{\"thread\":$(described "$thread")}"; else refuse "thread not loaded: $thread"; fi ;;
    thread/turns/list) answer "{\"data\":[$(cat "$here/turns.$thread" 2>/dev/null)],\"nextCursor\":null}" ;;
    thread/list) answer "{\"data\":[$(cat "$here/list" 2>/dev/null)],\"nextCursor\":$(cat "$here/next" 2>/dev/null || echo null)}" ;;
    # In `found` stand the chats with the word that is looked for.
    thread/search) if [ -e "$here/found" ]; then answer "{\"data\":[$(cat "$here/found")],\"nextCursor\":null}"; else refuse "unknown method $method"; fi ;;
    thread/backgroundTerminals/terminate)
      process=$(field processId)
      if [ -e "$here/process.$process" ]; then over "$process" failed -1; answer '{"terminated":true}'; else answer '{"terminated":false}'; fi ;;
    thread/backgroundTerminals/list)
      list=$(ls "$here" | sed -n 's/^process\.\(.*\)/{"itemId":"p\1","processId":"\1"}/p' | paste -s -d , -); answer "{\"data\":[$list],\"nextCursor\":null}" ;;
    thread/loaded/list) answer "{\"data\":[$(ls "$here" | sed -n 's/^loaded\.\(.*\)/"\1"/p' | paste -s -d , -)],\"nextCursor\":null}" ;;
    thread/unsubscribe)
      if [ -e "$here/gone.$thread" ]; then answer '{"status":"notLoaded"}'; continue; fi
      rm -f "$here/loaded.$thread"
      all_over "failed -1"; answer '{"status":"unsubscribed"}'; say "{\"method\":\"thread/closed\",\"params\":{\"threadId\":\"$thread\"}}" ;;
    # Codex changes an open agent of an older model, and none of a newer one.
    thread/settings/update)
      if [ -e "$here/older.$thread" ]; then answer '{}'; else refuse "direct app-server input is not allowed for multi-agent v2 sub-agents"; fi ;;
    thread/name/set) answer '{}'; say "{\"method\":\"thread/name/updated\",\"params\":{\"threadId\":\"$thread\",\"threadName\":\"$(field name)\"}}" ;;
    thread/archive | thread/unarchive)
      if [ $method = thread/archive ]; then all_over "failed -1"; : > "$here/archived.$thread"; else rm "$here/archived.$thread"; fi
      answer '{}'; say "{\"method\":\"${method}d\",\"params\":{\"threadId\":\"$thread\"}}" ;;
    thread/compact/start)
      # Of a chat that was opened only now it says the numbers first.
      answer '{}'; used; sleep 0.1; begun; tell turn/started "\"turn\":{\"id\":\"$turn\"}"
      item started '{"type":"contextCompaction","id":"k"}'; waits; item completed '{"type":"contextCompaction","id":"k"}'; ended completed ;;
    turn/start)
      if [ -e "$here/forbidden" ] && [ -n "$(field approvalPolicy)" ]; then refuse "$(cat "$here/forbidden")"; continue; fi
      begun; case "$text" in *unanswered*) ;; *) answer "{\"turn\":{\"id\":\"$turn\"}}" ;; esac
      tell turn/started "\"turn\":{\"id\":\"$turn\"}"; said; act ;;
    turn/steer)
      running
      if [ -z "$turn" ]; then refuse "no active turn to steer"; else
        answer "{\"turnId\":\"$turn\"}"
        case "$text" in later*) ;; *) said ;; esac
        case "$text" in done*) all_over; words "Done."; used; ended completed ;; esac
      fi ;;
    turn/interrupt)
      running
      [ -n "$(field turnId)" ] || tell turn/started "\"turn\":{\"id\":\"$turn\"}"
      if [ -n "$turn" ]; then ended interrupted; answer '{}'; late; fi ;;
    "")
      # An answer to a question.
      thread=$(cat "$here/asker" 2>/dev/null || ls "$here" | sed -n 's/^turn\.//p' | head -1); running
      printf '%s\n' "$line" >> "$here/answers"
      say "{\"method\":\"serverRequest/resolved\",\"params\":{\"threadId\":\"$thread\",\"requestId\":0}}"
      # What becomes of the command it was about: a server goes on.
      if [ -e "$here/asked" ]; then
        read -r one about command < "$here/asked"; rm "$here/asked"
        case "$about $line" in
          p*ccept*) echo "$thread $turn $command" > "$here/process.${about#p}" ;;
          *ccept*) item completed "{\"type\":\"commandExecution\",\"id\":\"$about\",\"command\":\"$command\",\"status\":\"completed\",\"exitCode\":0,\"commandActions\":[]}" ;;
          *) item completed "{\"type\":\"commandExecution\",\"id\":\"$about\",\"command\":\"$command\",\"status\":\"declined\",\"commandActions\":[]}" ;;
        esac
      fi
      words "Thank you."; used; ended completed ;;
    *) refuse "unknown method $method" ;;
  esac
done
echo "end" >> "$here/started"
# A server that does not end when its input does, with a command that goes on too.
[ -e "$here/stubborn" ] && { sleep 60 & echo $! > "$here/child"; wait; }
exit 0
