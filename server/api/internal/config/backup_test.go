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

func TestBackupSFTPSettings(t *testing.T) {
	vars := map[string]string{
		"REQUARA_BACKUP_SFTP_HOST": " backup.example.com ", "REQUARA_BACKUP_SFTP_PORT": "2222",
		"REQUARA_BACKUP_SFTP_USER": "requara", "REQUARA_BACKUP_SFTP_DIR": "/srv/backups",
	}
	s, err := backupSFTPSettings(func(k string) string { return vars[k] })
	if err != nil || s.Host != "backup.example.com" || s.Port != 2222 || s.User != "requara" || s.Dir != "/srv/backups" {
		t.Errorf("got %+v %v", s, err)
	}
	if s.PrivateKey != "" || s.KnownHosts != "" {
		t.Error("the key must come from OpenBao, not the environment")
	}
	for _, p := range []string{"ssh", "0", "70000"} {
		vars["REQUARA_BACKUP_SFTP_PORT"] = p
		if _, err := backupSFTPSettings(func(k string) string { return vars[k] }); err == nil {
			t.Errorf("port %q: want an error", p)
		}
	}
}

func TestBackupS3Settings(t *testing.T) {
	vars := map[string]string{
		"REQUARA_BACKUP_S3_ENDPOINT": " http://seaweedfs:8333 ", "REQUARA_BACKUP_S3_REGION": "us-east-1",
		"REQUARA_BACKUP_S3_BUCKET": "backups", "REQUARA_BACKUP_S3_PREFIX": "requara/", "REQUARA_BACKUP_S3_PATH_STYLE": "true",
	}
	s := backupS3Settings(func(k string) string { return vars[k] })
	if s.Endpoint != "http://seaweedfs:8333" || s.Region != "us-east-1" || s.Bucket != "backups" || s.Prefix != "requara/" || !s.PathStyle {
		t.Errorf("got %+v", s)
	}
	if s.AccessKey != "" || s.SecretKey != "" {
		t.Error("keys must come from OpenBao, not the environment")
	}
}
