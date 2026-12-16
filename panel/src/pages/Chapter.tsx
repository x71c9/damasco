import type { ReactNode } from 'react'
import { Icon } from '../components/icons'

interface ChapterProps {
  /** The anchor of the chapter, for the outline and for links. */
  id: string
  title: string
  /** A line under the title: what is inside, in a few words. */
  summary?: string
  /** Something inside needs a change. */
  invalid?: boolean
  open: boolean
  onOpen: (open: boolean) => void
  /** Settings of the page rather than its content: the left half only. */
  narrow?: boolean
  children: ReactNode
}

/** A part of the editor, under its title, that opens and closes. What is
 * inside stays there while it is closed: the text editors keep their undo,
 * and the browser's find opens the chapter it finds words in. */
export function Chapter({ id, title, summary, invalid = false, open, onOpen, narrow = false, children }: ChapterProps) {
  return (
    <details
      id={id}
      className={`chapter${narrow ? ' chapter-narrow' : ''}`}
      data-invalid={invalid || undefined}
      open={open}
      // `toggle` also comes as the chapter appears open, and from boxes inside.
      onToggle={(event) => {
        if (event.target === event.currentTarget && event.currentTarget.open !== open) {
          onOpen(event.currentTarget.open)
        }
      }}
    >
      <summary className="chapter-head">
        <span className="chapter-heading">
          <span className="chapter-title" role="heading" aria-level={2}>
            {title}
          </span>
          {summary && <span className="chapter-summary">{summary}</span>}
        </span>
        {invalid && <span className="chapter-problem">Needs a change</span>}
        <span className="chapter-chevron">
          <Icon name="chevronDown" size={16} strokeWidth={2} />
        </span>
      </summary>
      <div className="chapter-body">{children}</div>
    </details>
  )
}
