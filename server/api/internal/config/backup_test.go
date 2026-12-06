package config

import "testing"

func TestBackupSettings(t *testing.T) {
	for _, tc := range []struct{ env, method, dir, wantMethod, wantDir string }{
		{"prod", "", "", "file", "/var/lib/requara/backups"},
		{"dev", "", "", "off", "/var/lib/requara/backups"},
		{"dev", "File", "/b", "file", "/b"},
		{"prod", "off", "", "off", "/var/lib/requara/backups"},
		{"prod", "database", "", "database", "/var/lib/requara/backups"},
	} {
		vars := map[string]string{"REQUARA_BACKUP_METHOD": tc.method, "REQUARA_BACKUP_DIR": tc.dir}
		m, d := backupSettings(func(k string) string { return vars[k] }, tc.env)
		if m != tc.wantMethod || d != tc.wantDir {
			t.Errorf("%+v: got %q %q", tc, m, d)
		}
	}
}

func TestBackupKeep(t *testing.T) {
	for v, want := range map[string]int{"": 5, "0": 0, " 3 ": 3} {
		n, err := backupKeep(func(string) string { return v })
		if err != nil || n != want {
			t.Errorf("%q: got %d %v, want %d", v, n, err, want)
		}
	}
	for _, v := range []string{"-1", "five"} {
		if _, err := backupKeep(func(string) string { return v }); err == nil {
			t.Errorf("%q: want an error", v)
		}
	}
}
