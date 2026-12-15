package attachments

import "testing"

func TestFormatPathReferenceRoundTrip(t *testing.T) {
	cases := []struct {
		name string
		path string
		want string
	}{
		{
			name: "plain path stays unquoted",
			path: "/tmp/mekugi-session-thr-1/user_messages/msg-a1b2c3d4",
			want: "@/tmp/mekugi-session-thr-1/user_messages/msg-a1b2c3d4",
		},
		{
			name: "path with spaces uses single quotes",
			path: "/tmp/dir with spaces/user_messages/msg-1",
			want: "@'/tmp/dir with spaces/user_messages/msg-1'",
		},
		{
			name: "path with single quote falls back to double quotes",
			path: "/tmp/a'b/msg-1",
			want: `@"/tmp/a'b/msg-1"`,
		},
		{
			name: "trailing punctuation uses single quotes",
			path: "/tmp/file.",
			want: "@'/tmp/file.'",
		},
		{
			name: "special delimiter uses single quotes",
			path: "/tmp/file(1)",
			want: "@'/tmp/file(1)'",
		},
		{
			name: "empty path uses empty single quotes",
			path: "",
			want: "@''",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := FormatPathReference(tc.path)
			if got != tc.want {
				t.Fatalf("FormatPathReference(%q) = %q, want %q", tc.path, got, tc.want)
			}
			if tc.path == "" {
				return
			}
			ref, err := ParseReference(got)
			if err != nil || ref.Path != tc.path {
				t.Fatalf("ParseReference(%q) = %+v, err=%v; want path %q", got, ref, err, tc.path)
			}
		})
	}
}
