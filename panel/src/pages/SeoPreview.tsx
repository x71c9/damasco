/** Shown lengths of search results: longer text is cut at a word, with the
 * three dots search engines put. */
export const TITLE_SHOWN = 60
export const DESCRIPTION_SHOWN = 160

function cut(text: string, shown: number): string {
  if (text.length <= shown) return text
  const part = text.slice(0, shown)
  const word = part.replace(/\s+\S*$/u, '')
  return `${word || part} ...`
}

interface GoogleResultProps {
  /** The site's address without the scheme, such as `example.com`. */
  site: string | null
  /** The page's address on the site, such as `/about`. */
  path: string
  title: string
  description: string
}

/** The page as a result on Google: Google's type, colours and lengths, in
 * its light or dark look after the panel's. */
export function GoogleResult({ site, path, title, description }: GoogleResultProps) {
  const host = site ?? 'example.com'
  const trail = path.split('/').filter(Boolean)
  return (
    <div className="google-result" aria-label="Preview of the result on Google">
      <div className="google-site">
        <span className="google-icon" aria-hidden="true">
          {host.charAt(0).toUpperCase()}
        </span>
        <span className="google-where">
          <span className="google-name">{host}</span>
          <span className="google-url">{['https://' + host, ...trail].join(' › ')}</span>
        </span>
      </div>
      <p className="google-title">{cut(title, TITLE_SHOWN)}</p>
      <p className="google-text">{cut(description, DESCRIPTION_SHOWN)}</p>
    </div>
  )
}

interface SharedLinkProps {
  site: string | null
  /** The picture shown with the link, or none: then the site picks one. */
  image: string | null
  title: string
  description: string
}

/** The page's link as it appears in a message: picture, site, title and
 * the start of the description. */
export function SharedLink({ site, image, title, description }: SharedLinkProps) {
  return (
    <div className="shared-link" aria-label="Preview of the link in a message">
      {image ? (
        <img className="shared-link-image" src={image} alt="" />
      ) : (
        <span className="shared-link-image shared-link-none">The first picture of the page</span>
      )}
      <span className="shared-link-text">
        <span className="shared-link-site">{site ?? 'example.com'}</span>
        <span className="shared-link-title">{title}</span>
        <span className="shared-link-description">{description}</span>
      </span>
    </div>
  )
}
