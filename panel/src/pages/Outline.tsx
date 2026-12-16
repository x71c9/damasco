import { useEffect, useState, type RefObject } from 'react'

export interface OutlineItem {
  /** The anchor of the chapter. */
  id: string
  title: string
  /** Something in the chapter needs a change. */
  invalid?: boolean
}

interface OutlineProps {
  items: OutlineItem[]
  /** The element that scrolls the chapters. */
  scroller: RefObject<HTMLElement | null>
}

/** The chapters of the editor, the one in view marked. Shown beside them
 * only when the editor is wide enough to spare the room. */
export function Outline({ items, scroller }: OutlineProps) {
  const [current, setCurrent] = useState<string | null>(null)
  const ids = items.map((item) => item.id).join(' ')

  useEffect(() => {
    const root = scroller.current
    if (!root) return
    const anchors = ids.split(' ')
    const seen = new Map<string, boolean>()
    // In view: the band under the sticky header, down to the middle of the
    // window. The first chapter in that band is the current one.
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) seen.set(entry.target.id, entry.isIntersecting)
        const first = anchors.find((id) => seen.get(id))
        if (first) setCurrent(first)
      },
      { root, rootMargin: '-96px 0px -50% 0px' },
    )
    for (const id of anchors) {
      const element = document.getElementById(id)
      if (element) observer.observe(element)
    }
    return () => observer.disconnect()
  }, [ids, scroller])

  const go = (id: string) => {
    const element = document.getElementById(id)
    if (!element) return
    if (element instanceof HTMLDetailsElement) element.open = true
    const still = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    element.scrollIntoView({ block: 'start', behavior: still ? 'auto' : 'smooth' })
    setCurrent(id)
  }

  return (
    <nav className="outline" aria-label="Parts of the page">
      {items.map((item) => (
        <a
          key={item.id}
          href={`#${item.id}`}
          className="outline-item"
          aria-current={item.id === (current ?? items[0]?.id) ? 'location' : undefined}
          onClick={(event) => {
            event.preventDefault()
            go(item.id)
          }}
        >
          <span className="outline-title">{item.title}</span>
          {item.invalid && <span className="outline-problem" role="img" aria-label="Needs a change" />}
        </a>
      ))}
    </nav>
  )
}
