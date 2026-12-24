package presentation

import "slices"

type SkillSet []string

func (s SkillSet) With(names ...string) SkillSet {
	for _, name := range names {
		if !slices.Contains(s, name) {
			s = append(s, name)
		}
	}
	return s
}
