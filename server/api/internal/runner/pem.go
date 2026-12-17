package runner

import "strings"

// repairPEM puts back the line breaks of a PEM block that lost them, as when a
// key is pasted into a single-line field: each "-----BEGIN X-----" …
// "-----END X-----" block with no line break between its markers gets its body
// without white space, on lines of 64 characters, and the markers on lines of
// their own. Blocks that have line breaks, and the text around blocks, are
// kept as they are, so a normal PEM passes unchanged (issue #982).
func repairPEM(s string) string {
	const begin, dashes = "-----BEGIN ", "-----"
	var b strings.Builder
	for {
		i := strings.Index(s, begin)
		if i < 0 {
			break
		}
		after := s[i+len(begin):]
		j := strings.Index(after, dashes)
		if j < 0 {
			break
		}
		label := after[:j]
		end := dashes + "END " + label + dashes
		k := strings.Index(after[j+len(dashes):], end)
		if k < 0 || strings.Contains(label, "\n") {
			b.WriteString(s[:i+len(begin)])
			s = after
			continue
		}
		body := after[j+len(dashes) : j+len(dashes)+k]
		stop := i + len(begin) + j + len(dashes) + k + len(end)
		// A body with line breaks is fine as it is; one with other than ASCII
		// isn't a PEM body, and keeps today's error.
		if strings.Contains(body, "\n") || !isASCII(body) {
			b.WriteString(s[:stop])
			s = s[stop:]
			continue
		}
		b.WriteString(s[:i])
		if b.Len() > 0 && !strings.HasSuffix(b.String(), "\n") {
			b.WriteByte('\n')
		}
		b.WriteString(begin + label + dashes + "\n")
		data := strings.Join(strings.Fields(body), "")
		for len(data) > 64 {
			b.WriteString(data[:64] + "\n")
			data = data[64:]
		}
		if data != "" {
			b.WriteString(data + "\n")
		}
		b.WriteString(end + "\n")
		s = strings.TrimLeft(s[stop:], " \t")
	}
	b.WriteString(s)
	return b.String()
}

func isASCII(s string) bool {
	for i := 0; i < len(s); i++ {
		if s[i] >= 0x80 {
			return false
		}
	}
	return true
}
