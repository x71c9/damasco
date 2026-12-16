import type { PageSummary } from '../api'
import { Chapter } from './Chapter'
import { FieldInputs } from './FieldInputs'
import { chapterId, firstWords, hasProblem, inputsIn, type FieldSection } from './sections'

interface FieldSectionsProps {
  sections: FieldSection[]
  value: Record<string, unknown>
  onChange: (value: Record<string, unknown>) => void
  problems: Record<string, string>
  pages: PageSummary[]
  editable: boolean
  /** The chapters the person opened or closed, kept by the editor. */
  open: Record<string, boolean>
  onOpen: (open: Record<string, boolean>) => void
}

/** What a chapter holds: how many fields while open, the first words
 * written in it while closed. */
function summaryOf(section: FieldSection, value: Record<string, unknown>, open: boolean): string {
  const only = section.fields.length === 1 ? section.fields[0] : null
  if (only?.type === 'list') {
    const items = value[only.name]
    const count = Array.isArray(items) ? items.length : 0
    return count === 0 ? 'Empty' : `${count} ${count === 1 ? 'item' : 'items'}`
  }
  const words = open ? '' : firstWords(section.fields, value)
  if (words) return words
  const count = inputsIn(section.fields)
  return `${count} ${count === 1 ? 'field' : 'fields'}`
}

/** The fields of a page type, one chapter per section. */
export function FieldSections({ sections, value, onChange, problems, pages, editable, open, onOpen }: FieldSectionsProps) {
  return (
    <>
      {sections.map((section, index) => {
        const isOpen = open[section.key] ?? true
        return (
          <Chapter
            key={section.key}
            id={chapterId(index)}
            title={section.title}
            summary={summaryOf(section, value, isOpen)}
            invalid={section.fields.some((field) => hasProblem(problems, `fields.${field.name}`))}
            open={isOpen}
            onOpen={(now) => onOpen({ ...open, [section.key]: now })}
          >
            <FieldInputs
              fields={section.fields}
              value={value}
              onChange={onChange}
              problems={problems}
              path="fields"
              pages={pages}
              editable={editable}
              titled={section.titled}
              prefix={section.title}
            />
          </Chapter>
        )
      })}
    </>
  )
}
