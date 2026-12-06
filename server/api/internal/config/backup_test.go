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
