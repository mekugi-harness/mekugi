package launch

import (
	"slices"
	"strings"
	"testing"
)

func TestAppServerResumeArgv(t *testing.T) {
	for _, args := range [][]string{
		{"--yolo", "--enable", "instant_interrupt", "--high"},
		{"--yolo", "resume", "--last", "--enable", "instant_interrupt", "--high"},
		{"resume", "old-thread", "--yolo", "--enable", "instant_interrupt", "--high"},
		{"--yolo", "resume", "--enable", "instant_interrupt", "--high"},
	} {
		if _, err := appServerArgs(expandReasoningShortcuts(args)); err != nil {
			t.Fatal(err)
		}
		routerArgs := []string{"--debug"}
		got := appServerResumeArgv("/opt/my tools/mekugi", routerArgs, args)
		want := []string{"/opt/my tools/mekugi", "--debug", "codex", "--yolo", "--enable", "instant_interrupt", "--high"}
		if !slices.Equal(got, want) {
			t.Fatalf("resume argv for %q = %q, want %q", args, got, want)
		}
		if launch, err := appServerArgs(expandReasoningShortcuts(append(got[3:], "resume", "actual-thread"))); err != nil || launch.resume != "actual-thread" {
			t.Fatalf("continuation is not accepted: %q, %v", launch.resume, err)
		}
	}
	args := []string{"--yolo", "-m", "resume", "--config", "key='--last'", "--enable=instant_interrupt", "-C", "resume", "--add-dir=assets", "resume", "--last"}
	got := appServerResumeArgv("mekugi", nil, args)
	want := append([]string{"mekugi", "codex"}, args[:len(args)-2]...)
	if !slices.Equal(got, want) {
		t.Fatalf("option values changed: %q, want %q", got, want)
	}
}

func TestAppServerArgs(t *testing.T) {
	for _, yolo := range []string{"--yolo", "--dangerously-bypass-approvals-and-sandbox"} {
		launch, err := appServerArgs([]string{yolo, "-c", "features.test=true", "--config=foo=42", "--model", "model-name"})
		got, bypass := launch.args, launch.yolo
		want := []string{"-c", "features.test=true", "--config=foo=42", "-c", `model="model-name"`, "-c", `approval_policy="never"`, "-c", `sandbox_mode="danger-full-access"`}
		if err != nil || !bypass || !slices.Equal(got, want) {
			t.Fatalf("appServerArgs(%s) = %q, %v, %v; want %q", yolo, got, bypass, err, want)
		}
	}
}

// Without --yolo, Codex's configured approval and sandbox policy applies,
// including an explicit override, and the UI answers approvals.
func TestAppServerArgsApprovalMode(t *testing.T) {
	for _, tc := range []struct {
		args []string
		want []string
	}{
		{nil, []string{}},
		{[]string{"-c", `approval_policy="never"`}, []string{"-c", `approval_policy="never"`}},
		{[]string{"-m", "gpt-6-sol"}, []string{"-c", `model="gpt-6-sol"`}},
	} {
		launch, err := appServerArgs(tc.args)
		got, thread, bypass := launch.args, launch.resume, launch.yolo
		if err != nil || bypass || thread != "" || !slices.Equal(got, tc.want) {
			t.Fatalf("appServerArgs(%q) = %q, %q, %v, %v; want %q in approval mode", tc.args, got, thread, bypass, err, tc.want)
		}
	}
}

func TestAppServerInstantInterruptOptIn(t *testing.T) {
	for _, options := range [][]string{
		nil,
		{"--enable", "instant_interrupt"},
		{"--enable=instant_interrupt"},
		{"--disable", "instant_interrupt"},
		{"--disable=instant_interrupt"},
		{"-c", "features.instant_interrupt=true"},
		{"--config=features.instant_interrupt=false"},
		{"--enable", "instant_interrupt", "--disable", "instant_interrupt", "--enable", "code_mode"},
	} {
		for _, resume := range [][]string{nil, {"resume", "thread-id"}, {"resume", "--last"}} {
			input := append([]string{"--yolo"}, options...)
			input = append(input, resume...)
			launch, err := appServerArgs(input)
			got := launch.args
			want := slices.Clone(options)
			want = append(want, "-c", `approval_policy="never"`, "-c", `sandbox_mode="danger-full-access"`)
			if err != nil || !slices.Equal(got, want) {
				t.Fatalf("appServerArgs(%q) = %q, %v; want %q", input, got, err, want)
			}
			// The final wrapper must neither override the opt-in nor enable it
			// by default, including resumed launches.
			wrapped := got
			if !slices.Equal(wrapped[:len(want)], want) {
				t.Fatalf("wrapper changed host options: %q", wrapped)
			}
			for _, arg := range wrapped[len(want):] {
				if strings.Contains(arg, "instant_interrupt") {
					t.Fatalf("wrapper imposed instant_interrupt: %q", wrapped)
				}
			}
		}
	}
}

func TestAppServerFeatureToggleMissingValue(t *testing.T) {
	for _, options := range [][]string{{"--enable"}, {"--disable"}, {"--enable="}, {"--disable="}, {"--enable", ""}, {"--disable", "--yolo"}} {
		if _, err := appServerArgs(append([]string{"--yolo"}, options...)); err == nil {
			t.Fatalf("accepted missing feature: %q", options)
		}
	}
}

func TestAppServerModelFlagForms(t *testing.T) {
	for _, args := range [][]string{{"-m", "gpt-6-sol"}, {"--model", "gpt-6-sol"}, {"-m=gpt-6-sol"}, {"--model=gpt-6-sol"}} {
		launch, err := appServerArgs(append([]string{"--yolo"}, args...))
		got := launch.args
		if err != nil || !slices.Contains(got, `model="gpt-6-sol"`) {
			t.Fatalf("model option %q: %q %v", args, got, err)
		}
	}
}

func TestAppServerArgsRejectsUnmappedAuthorization(t *testing.T) {
	for _, args := range [][]string{{"--vcs-guard=false"}, {"--full-auto"}, {"--yolo", "--full-auto"}, {"--yolo", "prompt"}, {"--yolo", "--model"}, {"--yolo", "-c"}, {"--yolo", "--sandbox", "workspace-write"}, {"--ask-for-approval", "never"}} {
		if launch, err := appServerArgs(args); err == nil {
			t.Errorf("appServerArgs(%q) = %q, wanted rejection", args, launch.args)
		}
	}
}

func TestAppServerResumeArgs(t *testing.T) {
	for _, args := range [][]string{{"--yolo", "resume", "thread-id"}, {"resume", "thread-id", "--yolo", "-m", "gpt-6-sol"}} {
		launch, err := appServerArgs(args)
		got, thread := launch.args, launch.resume
		if err != nil || thread != "thread-id" || slices.Contains(got, "app-server") || slices.Contains(got, "resume") || slices.Contains(got, thread) {
			t.Fatalf("resume launch: %q %q %v", got, thread, err)
		}
	}
	for _, args := range [][]string{{"--yolo", "--last"}, {"--yolo", "resume", "id", "--last"}, {"--yolo", "resume", "--last", "id"}, {"--yolo", "resume", "--last", "--last"}, {"--yolo", "resume", ""}, {"--yolo", "resume", "id", "resume", "other"}, {"--yolo", "resume", "id", "prompt"}} {
		if _, err := appServerArgs(args); err == nil {
			t.Fatalf("accepted unsupported resume: %q", args)
		}
	}
}

func TestAppServerResumeLastArgs(t *testing.T) {
	for _, args := range [][]string{{"--yolo", "resume", "--last"}, {"resume", "--last", "--yolo", "-m", "gpt-6-sol"}, {"resume", "--yolo", "--last"}} {
		launch, err := appServerArgs(args)
		got, thread := launch.args, launch.resume
		if err != nil || thread != "--last" || slices.Contains(got, "app-server") || slices.Contains(got, "resume") || slices.Contains(got, "--last") {
			t.Fatalf("resume last launch: %q %q %v", got, thread, err)
		}
	}
}

func TestAppServerResumePickerArgs(t *testing.T) {
	for _, args := range [][]string{{"--yolo", "resume"}, {"resume", "--yolo", "-m", "gpt-6-sol"}} {
		launch, err := appServerArgs(args)
		got, thread := launch.args, launch.resume
		if err != nil || thread != "--pick" || slices.Contains(got, "app-server") || slices.Contains(got, "resume") {
			t.Fatalf("resume picker launch: %q %q %v", got, thread, err)
		}
	}
	for _, args := range [][]string{{"resume"}, {"resume", "--last"}, {"resume", "id"}} {
		if launch, err := appServerArgs(args); err != nil || launch.yolo {
			t.Fatalf("approval-mode resume %q: %v, %v", args, launch.yolo, err)
		}
	}
}

func TestNativeAppServerFeatureArgs(t *testing.T) {
	launch, err := appServerArgs([]string{"--enable=instant_interrupt", "-c", "features.instant_interrupt=false", "--disable", "instant_interrupt"})
	if err != nil {
		t.Fatal(err)
	}
	got := nativeAppServerArgs(launch.args)
	if slices.Contains(got, "app-server") || slices.Contains(got, "--enable") || slices.Contains(got, "--disable") {
		t.Fatalf("CLI-only arguments reached standalone server: %q", got)
	}
	want := []string{"-c", "features.instant_interrupt=true", "-c", "features.instant_interrupt=false"}
	if !slices.Equal(got[len(got)-len(want):], want) {
		t.Fatalf("effective feature settings: %q", got)
	}
}
