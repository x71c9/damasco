import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { ApiError, media as mediaApi, openPreview, pageTypes, pages, type Page, type PageSummary, type PageType } from '../api'
import { PendingState } from '../changes/changes'
import { useChanges } from '../changes/context'
import { Button } from '../components/Button'
import { Dialog, DialogActions } from '../components/Dialog'
import { Field } from '../components/Field'
import { Icon } from '../components/icons'
import { MediaChooser } from '../media/MediaChooser'
import { PageNotice } from '../notices/Notices'
import { useNotices } from '../notices/context'
import { lockedNotice } from '../notices/locked'
import { dropParams, param } from '../navigation'
import { BlocksEditor, type Block } from './BlocksEditor'
import { Chapter } from './Chapter'
import { FieldSections } from './FieldSections'
import { Outline, type OutlineItem } from './Outline'
import { chapterId, hasProblem, sectionsOf } from './sections'
import { DESCRIPTION_SHOWN, GoogleResult, SharedLink, TITLE_SHOWN } from './SeoPreview'
import '../components/Page.css'
import './PageEditor.css'

/** The element of a field of the editor, by its name in the page:
 * `title`, `seo.description`, `fields.year`, `blocks.<id>`. */
function fieldElement(field: string): HTMLElement | null {
  const ids: Record<string, string> = {
    title: 'page-title',
    slug: 'page-slug',
    inside: 'page-parent',
    menu: 'page-menu',
    'seo.title': 'seo-title',
    'seo.description': 'seo-description',
    'seo.image': 'seo-image',
    'seo.hidden': 'seo-hidden',
  }
  const id =
    ids[field] ??
    (field.startsWith('fields.')
      ? field.replace(/[^a-zA-Z0-9]+/g, '-')
      : field.startsWith('blocks.')
        ? `block-${field.slice(7)}`
        : null)
  if (!id) return null
  return document.getElementById(id) ?? document.querySelector<HTMLElement>(`label[for="${CSS.escape(id)}"]`)
}

/** Opens the boxes an element is in, whatever the depth. */
function openAround(element: Element) {
  let box = element.closest('details')
  while (box) {
    box.open = true
    box = box.parentElement?.closest('details') ?? null
  }
}

/** Brings a field into view, puts the cursor in it and marks it for a
 * moment: the place the assistant pointed to. */
function pointTo(field: string): boolean {
  const element = fieldElement(field)
  if (!element) return false
  openAround(element)
  const box = element.closest<HTMLElement>('.field, .editor-block, .editor-check') ?? element
  const still = window.matchMedia('(prefers-reduced-motion: reduce)').matches
  box.scrollIntoView({ block: 'center', behavior: still ? 'auto' : 'smooth' })
  const target = element.matches('input, select, textarea, button, [contenteditable]')
    ? element
    : box.querySelector<HTMLElement>('input, select, textarea, [contenteditable="true"], button')
  target?.focus({ preventScroll: true })
  box.classList.remove('editor-pointed')
  void box.offsetWidth
  box.classList.add('editor-pointed')
  window.setTimeout(() => box.classList.remove('editor-pointed'), 2600)
  return true
}

/** A long text as tall as what is written in it, without a scrollbar of
 * its own. */
function grow(element: HTMLTextAreaElement | null) {
  if (!element) return
  element.style.height = 'auto'
  element.style.height = `${element.scrollHeight + 2}px`
}

/** JSON with the keys in order, to tell whether two pages are the same. */
function canonical(value: unknown): string {
  return JSON.stringify(value, (_, inner: unknown) =>
    inner && typeof inner === 'object' && !Array.isArray(inner)
      ? Object.fromEntries(Object.entries(inner).sort(([a], [b]) => a.localeCompare(b)))
      : inner,
  )
}

/** Every page inside `id`, at any depth. */
function inside(list: PageSummary[], id: string): Set<string> {
  const found = new Set<string>([id])
  let grew = true
  while (grew) {
    grew = false
    for (const page of list) {
      if (page.inside && found.has(page.inside) && !found.has(page.id)) {
        found.add(page.id)
        grew = true
      }
    }
  }
  return found
}

interface PageEditorProps {
  id: string
  /** The preview of the site, to open the page in. */
  previewUrl: string | null
  /** The site's address without the scheme, as search results show it. */
  site: string | null
  onBack: () => void
}

/** One page: title, fields of its type, text and media blocks, place on the
 * site, search engines. Saved as a whole, checked by the server. */
export function PageEditor({ id, previewUrl, site, onBack }: PageEditorProps) {
  const [saved, setSaved] = useState<Page | null>(null)
  const [draft, setDraft] = useState<Page | null>(null)
  const [list, setList] = useState<PageSummary[]>([])
  const [types, setTypes] = useState<PageType[]>([])
  const [locked, setLocked] = useState<string | null>(null)
  const [problems, setProblems] = useState<Record<string, string>>({})
  const [error, setError] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  const { changes, refresh: refreshChanges } = useChanges()
  const { notify, openChat } = useNotices()
  // The page as changed elsewhere (the assistant, another person) while
  // this one has unsaved changes.
  const [newer, setNewer] = useState<Page | null>(null)
  // The form scrolled under the header, which then shows its line.
  const [scrolled, setScrolled] = useState(false)
  // Raised when the form shows another version: the text editors read
  // their value once, so they start again.
  const [revision, setRevision] = useState(0)
  // The chapters opened or closed here, whatever version the form shows:
  // the sections of the type by their key, and `content`, `seo`, `place`.
  const [open, setOpen] = useState<Record<string, boolean>>({})
  const isOpen = (key: string) => open[key] ?? true
  const setOpenOne = (key: string) => (now: boolean) => setOpen((all) => ({ ...all, [key]: now }))
  const form = useRef<HTMLDivElement>(null)
  const card = useRef<HTMLDivElement>(null)
  const current = useRef({ saved, draft, saving })
  // The field the address points to (`?field=…`), from a button of the
  // assistant; taken again when the address changes on this page.
  const [pointed, setPointed] = useState(() => param('field'))
  useEffect(() => {
    const onPop = () => setPointed(param('field'))
    window.addEventListener('popstate', onPop)
    return () => window.removeEventListener('popstate', onPop)
  }, [])
  useEffect(() => {
    current.current = { saved, draft, saving }
  })
  const [leaving, setLeaving] = useState(false)

  useEffect(() => {
    pages.read(id).then(
      (page) => {
        setSaved(page)
        setDraft(page)
      },
      (err: unknown) => setError(err instanceof Error ? err.message : String(err)),
    )
    pageTypes.list().then(setTypes, () => {})
  }, [id])
  // The assistant may add or remove fields of a page type: the form shows
  // them after each change of the site, without reloading the panel.
  useEffect(() => {
    if (!changes) return
    let gone = false
    pageTypes.list().then(
      (list) => {
        if (!gone) setTypes(list)
      },
      () => {},
    )
    return () => {
      gone = true
    }
  }, [changes])
  // Something was saved on the site (a new build, an answer of the
  // assistant): the form follows when it holds no unsaved change.
  useEffect(() => {
    if (!changes) return
    let gone = false
    pages.read(id).then(
      (page) => {
        const { saved: before, draft: now, saving: busy } = current.current
        if (gone || busy || !before || canonical(before) === canonical(page)) return
        if (canonical(now) === canonical(before)) {
          setSaved(page)
          setDraft(page)
          setNewer(null)
          setRevision((n) => n + 1)
        } else {
          setNewer(page)
        }
      },
      () => {},
    )
    return () => {
      gone = true
    }
  }, [changes, id])
  const loadNewer = () => {
    if (!newer) return
    setSaved(newer)
    setDraft(newer)
    setNewer(null)
    setProblems({})
    setRevision((n) => n + 1)
  }

  // The other pages, for the parent and the links, and whether the
  // assistant is at work.
  const refresh = useCallback(() => {
    pages.list().then(
      (result) => {
        setList(result.pages)
        setLocked(result.locked)
      },
      () => {},
    )
  }, [])
  useEffect(() => {
    refresh()
    const timer = setInterval(refresh, 4000)
    return () => clearInterval(timer)
  }, [refresh])

  const dirty = useMemo(() => canonical(saved) !== canonical(draft), [saved, draft])
  const loaded = draft !== null
  const typed = types.length > 0
  useEffect(() => {
    if (!pointed || !loaded) return
    // Fields of the page type wait for the types.
    if (pointed.startsWith('fields.') && !typed) return
    const frame = requestAnimationFrame(() => {
      pointTo(pointed)
      setPointed(null)
      dropParams()
    })
    return () => cancelAnimationFrame(frame)
  }, [pointed, loaded, typed])
  // A save refused: the boxes with the fields to change open, and the first
  // one comes into view.
  useEffect(() => {
    if (Object.keys(problems).length === 0 || !form.current) return
    const marks = form.current.querySelectorAll<HTMLElement>('.field-error, [aria-invalid="true"], .type-invalid')
    marks.forEach(openAround)
    marks[0]?.scrollIntoView({ block: 'center' })
  }, [problems])
  const editable = !locked && !saving
  const type = types.find((t) => t.name === draft?.type)
  const sections = useMemo(() => sectionsOf(type?.fields ?? []), [type])
  const parentAddress = useMemo(() => {
    const parent = list.find((page) => page.id === draft?.inside)
    return parent ? parent.address.replace(/\/$/, '') : ''
  }, [list, draft?.inside])
  const blocked = useMemo(() => (draft ? inside(list, draft.id) : new Set<string>()), [list, draft])

  const change = (changes: Partial<Page>) => {
    setDraft((current) => (current ? { ...current, ...changes } : current))
    setError(null)
  }
  const changeSeo = (changes: Partial<Page['seo']>) =>
    setDraft((current) => (current ? { ...current, seo: { ...current.seo, ...changes } } : current))

  const blocks = (draft?.blocks ?? []) as Block[]

  const save = async () => {
    if (!draft || !dirty || !editable) return
    setSaving(true)
    setError(null)
    setProblems({})
    try {
      const { title, slug, inside: parent, menu, fields, seo } = draft
      const page = await pages.update(draft.id, {
        title,
        slug,
        inside: parent,
        menu,
        fields,
        blocks: draft.blocks,
        seo,
      })
      setSaved(page)
      setDraft(page)
      setNewer(null)
      refreshChanges()
    } catch (err) {
      if (err instanceof ApiError && err.problems.length) {
        setProblems(Object.fromEntries(err.problems.map((p) => [p.field, p.message])))
        setError('Some fields need a change')
      } else {
        const message = err instanceof Error ? err.message : String(err)
        notify({
          kind: 'problem',
          title: 'Couldn’t save',
          text: `${message.charAt(0).toUpperCase()}${message.slice(1)}. The changes are still here.`,
          action: { label: 'Try again', run: () => lastSave.current() },
        })
      }
    }
    setSaving(false)
  }

  // The latest save, for "Try again" of a notification shown earlier.
  const lastSave = useRef(save)
  useEffect(() => {
    lastSave.current = save
  })

  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if ((event.ctrlKey || event.metaKey) && event.key === 's') {
      event.preventDefault()
      save()
    }
  }

  if (!draft) {
    return (
      <section className="page-frame">
        <div className="page-card">
          <p className="editor-note">{error ?? 'Loading the page…'}</p>
        </div>
      </section>
    )
  }

  const problem = (field: string) => {
    const message = problems[field]
    return message ? message.charAt(0).toUpperCase() + message.slice(1) : null
  }
  const isHome = draft.inside === null
  const seoTitle = draft.seo.title ?? ''
  const seoDescription = draft.seo.description ?? ''
  const seoImage = (draft.seo.image as { media: string } | null)?.media ?? null
  const path = isHome ? '/' : `${parentAddress}/${draft.slug}`
  const anyProblem = (prefix: string) => Object.keys(problems).some((field) => field.startsWith(prefix))
  const outline: OutlineItem[] = [
    { id: 'chapter-title', title: 'Title', invalid: Boolean(problems.title) },
    ...sections.map((section, index) => ({
      id: chapterId(index),
      title: section.title,
      invalid: section.fields.some((field) => hasProblem(problems, `fields.${field.name}`)),
    })),
    { id: 'chapter-content', title: 'Page content', invalid: anyProblem('blocks') },
    { id: 'chapter-seo', title: 'Search and sharing', invalid: anyProblem('seo') },
    { id: 'chapter-place', title: 'Place on the site', invalid: Boolean(problems.inside || problems.slug) },
  ]

  return (
    <section className="page-frame" aria-labelledby="editor-title" onKeyDown={onKeyDown}>
      <div
        className="page-card editor-card"
        ref={card}
        onScroll={(event) => setScrolled(event.currentTarget.scrollTop > 0)}
      >
        <header className={`editor-head${scrolled ? " editor-head-stuck" : ""}`}>
          <button
            type="button"
            className="editor-back"
            aria-label="Back to all pages"
            title="All pages"
            onClick={() => (dirty ? setLeaving(true) : onBack())}
          >
            <Icon name="chevronLeft" size={20} strokeWidth={2} />
          </button>
          <div className="editor-heading">
            <h1 id="editor-title">{draft.title || 'Untitled page'}</h1>
            <span className="editor-status">
              {locked
                ? `Read-only while ${locked}`
                : dirty
                  ? 'Unsaved changes'
                  : <PendingState kind="pages" id={id} />}
            </span>
          </div>
          {previewUrl && (
            <Button
              className="editor-view"
              icon="eye"
              aria-label="View in preview"
              title="View in preview"
              onClick={() => openPreview(previewUrl, saved?.address ?? list.find((p) => p.id === id)?.address ?? '/')}
            >
              <span className="editor-view-label">View in preview</span>
            </Button>
          )}
          <Button variant="primary" onClick={save} disabled={!dirty || !editable}>
            {saving ? 'Saving…' : 'Save'}
          </Button>
        </header>

        {locked && <PageNotice notice={lockedNotice(locked, openChat)} />}

        {error && (
          <PageNotice
            notice={{
              kind: 'problem',
              title: error,
              text: Object.keys(problems).length ? 'They are marked below.' : undefined,
            }}
          />
        )}

        {newer && (
          <PageNotice
            notice={{
              kind: 'person',
              title: 'This page was changed elsewhere',
              text: 'Saving now keeps the changes made here over that version.',
              action: { label: 'Load the new version', run: loadNewer },
            }}
          />
        )}

        <div className="editor-layout" key={revision} ref={form}>
          <Outline items={outline} scroller={card} />
          <div className="editor-chapters">
            <section className="chapter chapter-plain" id="chapter-title" aria-label="Title">
              <Field
                id="page-title"
                label="Title"
                help="Also the name in the site menu."
                error={problem('title')}
                value={draft.title}
                disabled={!editable}
                onChange={(event) => change({ title: event.target.value })}
              />
            </section>

            {type && sections.length > 0 && (
              <FieldSections
                sections={sections}
                value={draft.fields}
                onChange={(fields) => change({ fields })}
                problems={problems}
                pages={list}
                editable={editable}
                open={open}
                onOpen={setOpen}
              />
            )}

            <Chapter
              id="chapter-content"
              title="Page content"
              summary={
                blocks.length === 0 ? 'No content yet' : `${blocks.length} ${blocks.length === 1 ? 'block' : 'blocks'}`
              }
              invalid={anyProblem('blocks')}
              open={isOpen('content')}
              onOpen={setOpenOne('content')}
            >
              <BlocksEditor
                blocks={blocks}
                onChange={(next) => change({ blocks: next })}
                editable={editable}
                problem={problem}
              />
            </Chapter>

            <Chapter
              id="chapter-seo"
              title="Search and sharing"
              summary="How the page appears on Google and when its link is shared in a message"
              invalid={anyProblem('seo')}
              open={isOpen('seo')}
              onOpen={setOpenOne('seo')}
              narrow
            >
              <Field
                id="seo-title"
                label="Title in search results"
                help={`Google shows about ${TITLE_SHOWN} characters. Empty: the page title.`}
                note={`${seoTitle.length} / ${TITLE_SHOWN}`}
                over={seoTitle.length > TITLE_SHOWN}
                error={problem('seo.title')}
                value={seoTitle}
                disabled={!editable}
                onChange={(event) => changeSeo({ title: event.target.value || null })}
              />
              <div className="field">
                <div className="field-head">
                  <label htmlFor="seo-description">Description in search results</label>
                  {problem('seo.description') ? (
                    <span className="field-error">{problem('seo.description')}</span>
                  ) : (
                    <span className={seoDescription.length > DESCRIPTION_SHOWN ? 'field-note field-over' : 'field-note'}>
                      {seoDescription.length} / {DESCRIPTION_SHOWN}
                    </span>
                  )}
                </div>
                <p id="seo-description-help" className="field-help">
                  Google shows about {DESCRIPTION_SHOWN} characters. Empty: the first text of the page.
                </p>
                <textarea
                  id="seo-description"
                  rows={3}
                  ref={grow}
                  aria-describedby="seo-description-help"
                  aria-invalid={Boolean(problem('seo.description')) || undefined}
                  value={seoDescription}
                  disabled={!editable}
                  onChange={(event) => {
                    grow(event.currentTarget)
                    changeSeo({ description: event.target.value || null })
                  }}
                />
              </div>
              <figure className="editor-look">
                <figcaption className="field-label">On Google</figcaption>
                <GoogleResult
                  site={site}
                  path={path}
                  title={seoTitle || draft.title}
                  description={seoDescription || 'The first text of the page.'}
                />
              </figure>
              <label className="editor-check">
                <input
                  id="seo-hidden"
                  type="checkbox"
                  checked={draft.seo.hidden}
                  disabled={!editable}
                  onChange={(event) => changeSeo({ hidden: event.target.checked })}
                />
                Hide from search engines
              </label>
              <div className="field" id="seo-image">
                <div className="field-head">
                  <span className="field-label">Image when shared</span>
                  {problem('seo.image') && <span className="field-error">{problem('seo.image')}</span>}
                </div>
                <p className="field-help">Shown on WhatsApp, Facebook, LinkedIn. Without one, the first picture of the page.</p>
                <MediaChooser
                  purpose="the image when shared"
                  value={(draft.seo.image as { media: string } | null) ?? null}
                  editable={editable}
                  onChange={(image) => changeSeo({ image })}
                />
              </div>
              <figure className="editor-look">
                <figcaption className="field-label">In a message</figcaption>
                <SharedLink
                  site={site}
                  image={seoImage ? mediaApi.fileUrl(seoImage) : null}
                  title={seoTitle || draft.title}
                  description={seoDescription || 'The first text of the page.'}
                />
              </figure>
            </Chapter>

            <Chapter
              id="chapter-place"
              title="Place on the site"
              summary="Where the page sits in the site and in its menu"
              invalid={Boolean(problem('inside') || problem('slug'))}
              open={isOpen('place')}
              onOpen={setOpenOne('place')}
              narrow
            >
              <div className="field">
                <div className="field-head">
                  <label htmlFor="page-parent">Parent</label>
                  {problem('inside') && <span className="field-error">{problem('inside')}</span>}
                </div>
                <select
                  id="page-parent"
                  value={draft.inside ?? ''}
                  disabled={!editable || isHome}
                  onChange={(event) => change({ inside: event.target.value })}
                >
                  {isHome && <option value="">None: this is the home page</option>}
                  {list
                    .filter((page) => !blocked.has(page.id))
                    .map((page) => (
                      <option key={page.id} value={page.id}>
                        {page.title} ({page.address})
                      </option>
                    ))}
                </select>
              </div>
              <div className="field">
                <div className="field-head">
                  <label htmlFor="page-slug">Address</label>
                  {problem('slug') && (
                    <span className="field-error" title={problem('slug') ?? ''}>
                      {problem('slug')}
                    </span>
                  )}
                </div>
                <div className="editor-address" data-disabled={!editable || isHome || undefined}>
                  <span className="editor-address-prefix">{parentAddress}/</span>
                  <input
                    id="page-slug"
                    value={draft.slug}
                    disabled={!editable || isHome}
                    aria-invalid={Boolean(problem('slug')) || undefined}
                    onChange={(event) => change({ slug: event.target.value })}
                  />
                </div>
              </div>
              <label className="editor-check">
                <input
                  id="page-menu"
                  type="checkbox"
                  checked={draft.menu}
                  disabled={!editable}
                  onChange={(event) => change({ menu: event.target.checked })}
                />
                Show it in the site menu
              </label>
            </Chapter>
          </div>
        </div>
      </div>

      {leaving && (
        <Dialog title="Leave without saving?" onClose={() => setLeaving(false)}>
          <p className="dialog-text">The changes made since the last save are lost.</p>
          <DialogActions>
            <Button onClick={() => setLeaving(false)} autoFocus>
              Keep editing
            </Button>
            <Button variant="danger" onClick={onBack}>
              Leave
            </Button>
          </DialogActions>
        </Dialog>
      )}
    </section>
  )
}
