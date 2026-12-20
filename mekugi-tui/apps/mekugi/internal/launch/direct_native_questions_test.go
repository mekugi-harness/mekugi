package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

const questionBatch = `{
	"id":"ask-live","type":"agentMessage","delivery":"async",
	"text":"Which fixtures should I update?\n- Everything\n- Changed parser\n\nWhat else?\n\nReview later?",
	"questions":[
		{"id":"q8","question":"Which fixtures should I update?","options":[
			{"label":"Everything"},
			{"label":"Changed parser","description":"Update affected fixtures only.",
			 "preview":{"kind":"text","text":"Keep the other fixtures."},"recommended":true}
		]},
		{"id":"q9","question":"What else?","options":[{"label":"Nothing"}]},
		{"id":"q10","question":"Review later?","options":[{"label":"Yes"}]}
	]
}`

func TestNativeAsyncQuestionInteraction(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["turn/steer"] = func(raw jsontext.Value) any {
		var params struct{ Input jsontext.Value }
		if err := json.Unmarshal(raw, &params, json.MatchCaseInsensitiveNames(true)); err != nil {
			return mockRPCError(err.Error())
		}
		echo := `{"threadId":"thr-main","turnId":"ask-turn","item":{"id":"echo","type":"userMessage","content":` + string(params.Input) + `}}`
		f.notify("item/started", echo)
		f.notify("item/completed", echo)
		return map[string]string{"turnId": "ask-turn"}
	}
	f.server.mu.Unlock()
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"ask-turn"}}`)
	ask := `{"threadId":"thr-main","turnId":"ask-turn","item":` + questionBatch + `}`
	f.notify("item/started", ask)
	f.notify("item/completed", ask)
	open := f.await(func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Questions) == 1 && slices.ContainsFunc(ev.Frame.Main.Entries, func(e activity.Entry) bool {
			return e.Kind == "question" && e.ItemComplete
		})
	})
	_ = f.rows(open, 74, 26)

	key := func(text string) {
		t.Helper()
		f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: text})
		f.client.refresh(time.Now())
	}
	sendAnswers := func() {
		t.Helper()
		i := slices.IndexFunc(f.client.calls, func(call *nativeClientCall) bool {
			return call.operation.Answers != nil
		})
		if i < 0 {
			t.Fatalf("question interaction did not schedule answers: %+v", f.client.prompts.questions)
		}
		call := f.client.calls[i]
		f.client.calls = slices.Delete(f.client.calls, i, i+1)
		f.send(call.operation)
	}
	key("\t") // Add a note to the preselected recommendation.
	editor, _ := f.client.selectedEditor()
	editor.InsertText("Keep the failing case ")
	editor.InsertImage("/tmp/answer.png")
	key("\r")     // Answer q8 and advance to q9.
	key("\x1b[C") // Leave q9 unanswered and go to q10.
	key("\x1d")   // Explicitly skip q10.
	key("\r")     // Confirm partial submission.
	sendAnswers()

	checkInput := func(method, turn string, want ...string) {
		t.Helper()
		f.server.mu.Lock()
		calls := slices.Clone(f.server.params[method])
		f.server.mu.Unlock()
		if len(calls) != 1 {
			t.Fatalf("%s calls: %s", method, calls)
		}
		var args struct {
			Thread string           `json:"threadId"`
			Turn   string           `json:"expectedTurnId"`
			Input  []jsontext.Value `json:"input"`
		}
		if err := json.Unmarshal(calls[0], &args); err != nil {
			t.Fatal(err)
		}
		if args.Thread != "thr-main" || args.Turn != turn || len(args.Input) != len(want) {
			t.Fatalf("wrong destination or parts: %s", calls[0])
		}
		for i, expected := range want {
			var part struct {
				Type string `json:"type"`
				Text string `json:"text"`
				Path string `json:"path"`
			}
			if err := json.Unmarshal(args.Input[i], &part); err != nil {
				t.Fatal(err)
			}
			if i == 0 && (part.Type != "text" || part.Text != expected) ||
				i > 0 && (part.Type != "localImage" || part.Path != expected) {
				t.Fatalf("input %d = %s, want %q", i, args.Input[i], expected)
			}
		}
	}
	checkInput("turn/steer", "ask-turn",
		`<question_answers>[{"id":"q8","choice":2,"note":"Keep the failing case [Image 1]"},{"id":"q10","skipped":true}]</question_answers>`,
		"/tmp/answer.png")

	f.notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"ask-turn","status":"completed"}}`)
	partial := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Interrupt.Turn == "" && len(ev.Frame.Questions) == 1 &&
			slices.ContainsFunc(ev.Frame.Main.Entries, func(e activity.Entry) bool {
				return e.Kind == "question_reply" && e.ItemComplete
			})
	})
	q := partial.Frame.Questions[0].Questions
	if !q[1].Pending || q[1].ID != "q9" || q[2].Pending || q[2].State != "skipped" ||
		!slices.Equal(q[0].Answer, []string{"Changed parser", "Keep the failing case [Image 1]"}) {
		t.Fatalf("partial reply retired the wrong questions: %+v", q)
	}

	_ = f.rows(partial, 74, 26)
	for _, char := range "Check the edge case" {
		key(string(char))
	}
	key("\r")
	sendAnswers()
	checkInput("turn/start", "", `<question_answers>[{"id":"q9","other":"Check the edge case"}]</question_answers>`)
	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	if len(f.server.params["thread/inputHistory/append"]) != 0 {
		t.Fatal("question reply saved to history")
	}
}

func TestUISnapshotNativeAsyncQuestionTranscript(t *testing.T) {
	f := newNativeParitySnapshot(t)
	question := jsontext.Value(strings.Replace(questionBatch, "ask-live", "item-91", 1))
	// The retained native user item combines selection text with its first text
	// part and adds the image separately. Other text quoting the tag stays user text.
	f.server.mu.Lock()
	f.server.overrides["thread/read"] = func(jsontext.Value) any {
		return map[string]any{"thread": map[string]any{"id": "thr-main", "turns": []map[string]any{{
			"id": "ask-turn", "items": []jsontext.Value{question, jsontext.Value(`{
				"id":"reply","type":"userMessage","content":[
					{"type":"text","text":"<question_answers>[{\"id\":\"q8\",\"choice\":2,\"note\":\"Keep the failing case [Image 1]\"},{\"id\":\"q9\",\"other\":\"Check the edge case\"},{\"id\":\"q10\",\"skipped\":true}]</question_answers>\n\n---\nUser selections:\n- Failing test: example"},
					{"type":"localImage","path":"/tmp/answer.png"}
				]
			}`), jsontext.Value(`{
				"id":"ordinary","type":"userMessage","content":[
					{"type":"text","text":"Explain the \u0060<question_answers>\u0060 tag."}
				]
			}`)},
		}}}}
	}
	f.server.mu.Unlock()
	f.conn.reloadThreadTranscript(f.ctx, "thr-main")
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 3
	})
	if len(ev.Frame.Questions) != 0 || ev.Frame.Main.Entries[1].Kind != "question_reply" ||
		ev.Frame.Main.Entries[2].Kind != "user" {
		t.Fatalf("wrong replay types or open prompts: %+v; %+v", ev.Frame.Main.Entries, ev.Frame.Questions)
	}
	const width = 74
	rows := append(f.rows(ev, width, 26), "plain after transcript")
	uisnapshot.AssertTerminal(t, "testdata/snapshots/native-parity-question-transcript.txt", rows, width)
}

func TestNativeLegacyAsyncQuestionReplay(t *testing.T) {
	f := newNativeParitySnapshot(t)
	const legacy = `<send_user_message_question_reply>[{"questionItemId":"[\"request_user_input_async\",\"ask-live\",1]","question":"What else?","answer":"Check the edge case"}]</send_user_message_question_reply>`
	const changed = `<send_user_message_question_reply>[
		{"questionItemId":"[\"request_user_input_async\",\"earlier-item-id\",2]","question":"Review later?","answer":"Yes, tomorrow"},
		{"questionItemId":"[\"request_user_input_async\",\"earlier-item-id\",0]","question":"Which fixtures should I update?","answer":"Pending confirmation"}
	]</send_user_message_question_reply>`
	const malformed = `<send_user_message_question_reply>[{"questionItemId":"[\"request_user_input_async\",\"ask-live\",0]","answer":"Everything"},{"questionItemId":"[\"request_user_input_async\",\"ask-live\",null]","answer":"Not a valid reply"}]</send_user_message_question_reply>`
	const compact = `<question_answers>[{"id":"q8","choice":1}]</question_answers>`
	item := func(id, message string, more ...map[string]string) jsontext.Value {
		t.Helper()
		raw, err := json.Marshal(map[string]any{
			"id": id, "type": "userMessage",
			"content": append([]map[string]string{{"type": "text", "text": message}}, more...),
		})
		if err != nil {
			t.Fatal(err)
		}
		return raw
	}
	duplicate := jsontext.Value(`{"id":"ask-again","type":"agentMessage","delivery":"async",
		"questions":[{"id":"q20","question":"Which fixtures should I update?"}]}`)
	ask := jsontext.Value(strings.ReplaceAll(questionBatch, "Review later?", `Review\nlater?`))
	turns := []map[string]any{
		{"id": "ask-turn", "items": []jsontext.Value{ask, duplicate}},
		{"id": "answer-turn", "items": []jsontext.Value{
			item("legacy", legacy),
			item("renumbered", changed),
			item("malformed", malformed),
			item("with-skill", compact, map[string]string{"type": "skill", "name": "review"}),
		}},
	}
	f.server.mu.Lock()
	f.server.overrides["thread/read"] = func(jsontext.Value) any {
		return map[string]any{"thread": map[string]any{"id": "thr-main", "turns": turns}}
	}
	f.server.mu.Unlock()
	f.conn.reloadThreadTranscript(f.ctx, "thr-main")
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 6
	})

	entries := ev.Frame.Main.Entries
	if entries[0].Kind != "question" || entries[2].Kind != "question_reply" || entries[2].Question != entries[0].Seq ||
		entries[3].Kind != "user" || entries[3].Text != "> Which fixtures should I update?\n\nPending confirmation" ||
		entries[4].Kind != "user" || entries[4].Text != malformed || entries[5].Kind != "user" || entries[5].Text != compact {
		t.Fatalf("legacy reply did not resolve inline or invalid text did not stay visible: %+v", entries)
	}
	if len(ev.Frame.Questions) != 2 {
		t.Fatalf("expected the partly answered batch to stay open: %+v", ev.Frame.Questions)
	}
	questions := ev.Frame.Questions[0].Questions
	if len(questions) != 3 || !questions[0].Pending || questions[1].ID != "q9" || questions[1].Pending ||
		!slices.Equal(questions[1].Answer, []string{"Check the edge case"}) || questions[2].Pending ||
		!slices.Equal(questions[2].Answer, []string{"Yes, tomorrow"}) || !ev.Frame.Questions[1].Questions[0].Pending {
		t.Fatalf("legacy reply resolved the wrong questions: %+v", questions)
	}
}

func TestNativeAsyncQuestionRoutesToOneOffTurn(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"main-turn"}}`)
	f.send(sessionapi.NativeOperation{Command: new("/oneoff Check the parser.")})
	f.notify("turn/started", `{"threadId":"thr-side","turn":{"id":"side-turn"}}`)
	f.notify("item/completed", `{"threadId":"thr-side","turnId":"side-turn","item":`+questionBatch+`}`)
	open := f.await(func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Questions) == 1 && ev.Frame.Questions[0].Thread == "thr-side"
	})
	answer := func(in prompt.AnswerInput) {
		f.send(sessionapi.NativeOperation{Answers: &sessionapi.NativeAnswers{
			Call: open.Frame.Questions[0].ID, Answers: []sessionapi.NativeQuestionAnswer{{AnswerInput: in}},
		}})
	}
	answer(prompt.AnswerInput{Question: "q8", Choice: 1})

	f.notify("turn/completed", `{"threadId":"thr-side","turn":{"id":"side-turn","status":"completed"}}`)
	f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Interrupt.Thread == "thr-side" && ev.Frame.View.Interrupt.Turn == ""
	})
	answer(prompt.AnswerInput{Question: "q9", Choice: 1, Draft: composer.Draft{Text: "Check the edge case"}})

	f.server.mu.Lock()
	defer f.server.mu.Unlock()
	steer, start := f.server.params["turn/steer"], f.server.params["turn/start"]
	if len(steer) != 1 || !strings.Contains(string(steer[0]), `"threadId":"thr-side"`) ||
		!strings.Contains(string(steer[0]), `"expectedTurnId":"side-turn"`) ||
		len(start) != 2 || !strings.Contains(string(start[1]), `"threadId":"thr-side"`) {
		t.Fatalf("answers used the wrong thread or turn: steer=%s start=%s", steer, start)
	}
}

func TestNativeRetainedDelegateAsyncQuestionsAreReadOnly(t *testing.T) {
	f := newNativeParitySnapshot(t)
	const reply = `{"id":"reply","type":"userMessage","content":[
		{"type":"text","text":"<question_answers>[{\"id\":\"q8\",\"choice\":2}]</question_answers>"}
	]}`
	f.server.mu.Lock()
	f.server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
		return map[string]any{
			"data": []map[string]any{
				{"id": "thr-main", "agentRole": "root", "status": map[string]any{"type": "idle"}},
				{
					"id": "thr-worker", "parentThreadId": "thr-main", "agentRole": "explorer",
					"source": map[string]any{"subAgent": map[string]any{"thread_spawn": map[string]any{
						"parent_thread_id": "thr-main", "depth": 1, "agent_path": "/root/worker",
					}}},
					"status": map[string]any{"type": "notLoaded"},
				},
			},
		}
	}
	f.server.overrides["thread/read"] = func(jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-worker","canAcceptDirectInput":false,
			"turns":[{"id":"retained-turn","items":[` + questionBatch + "," + reply + `]}]}}`)
	}
	f.server.mu.Unlock()
	f.conn.refreshSubtree(f.ctx, "thr-main")
	f.send(sessionapi.NativeOperation{Display: &sessionpresentation.DisplayIntent{
		Thread: sessionpresentation.Thread{ID: "thr-worker", Caller: "/root/worker"},
	}})
	replayed := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.View.Displayed.ID == "thr-worker" && ev.Frame.Agents != nil && len(ev.Frame.Agents.Entries) == 2
	})
	ask, answer := replayed.Frame.Agents.Entries[0], replayed.Frame.Agents.Entries[1]
	if ask.Kind != "question" || !strings.Contains(ask.Text, "└ Changed parser") ||
		answer.Kind != "question_reply" || answer.Question != ask.Seq || replayed.Frame.Facts.ActionRequired {
		t.Fatalf("delegate question should replay inline without an answer control: %+v", replayed.Frame)
	}
	_, err := f.conn.Send(f.ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{Answers: &sessionapi.NativeAnswers{
		Call: asyncQuestionTool + ":thr-worker:q8", Answers: []sessionapi.NativeQuestionAnswer{{
			AnswerInput: prompt.AnswerInput{Question: "q9", Choice: 1},
		}},
	}})
	if !errors.Is(err, sessionpresentation.ErrStaleIntent) {
		t.Fatalf("delegate answer submission returned %v", err)
	}
}

func TestNativeBlockingQuestionPickerResponse(t *testing.T) {
	for _, tc := range []struct {
		name string
		keys []string
		want string
	}{
		{"first", []string{"1", "\r"}, `{"id":"q1","choice":1}`},
		{"last with note", []string{"2", "\t", "n", "\r"}, `{"id":"q1","choice":2,"note":"n"}`},
		{"other", []string{"3", "x", "\r"}, `{"id":"q1","other":"x"}`},
		{"skip highlighted option", []string{"2", "\x1d", "\r"}, `{"id":"q1","skipped":true}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newNativeParitySnapshot(t)
			f.server.send(t, map[string]any{
				"jsonrpc": "2.0", "id": 108, "method": "item/tool/requestUserInput",
				"params": jsontext.Value(`{"threadId":"thr-main","turnId":"turn","itemId":"ask",
					"questions":[{"id":"q1","question":"Which scope?","options":[{"label":"Narrow"},{"label":"Broad"}]}]}`),
			})
			ev := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Questions) == 1 })
			f.rows(ev, 74, 26)
			for _, key := range tc.keys {
				f.client.dispatch(terminalsession.Input{Kind: terminalsession.KeyInput, Text: key})
				f.client.refresh(time.Now())
			}
			i := slices.IndexFunc(f.client.calls, func(call *nativeClientCall) bool { return call.operation.Answers != nil })
			if i < 0 {
				t.Fatal("picker did not submit answers")
			}
			f.send(f.client.calls[i].operation)
			// A subsequent RPC round trip ensures the peer has read the response.
			if err := f.conn.wire.Call(f.ctx, "thread/list", map[string]any{}, nil); err != nil {
				t.Fatal(err)
			}
			f.server.mu.Lock()
			got := string(f.server.responses["108"])
			f.server.mu.Unlock()
			if want := `{"answers":[` + tc.want + `]}`; got != want {
				t.Fatalf("native response = %s, want %s", got, want)
			}
		})
	}
}
