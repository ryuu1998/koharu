import type { KeyboardEvent } from 'react'

/** Moves focus between a grid's cards with the arrow keys, Home, and End. `selector` matches the
 * control each card holds. */
export function moveCardFocus(event: KeyboardEvent<HTMLElement>, selector: string) {
  const cards = [...event.currentTarget.querySelectorAll<HTMLElement>(selector)]
  const index = cards.indexOf(document.activeElement as HTMLElement)
  if (index < 0) return
  const top = (card: HTMLElement) => card.getBoundingClientRect().top
  const columns = cards.filter((card) => top(card) === top(cards[0])).length
  const next = {
    ArrowLeft: index - 1,
    ArrowRight: index + 1,
    ArrowUp: index - columns,
    ArrowDown: Math.min(index + columns, cards.length - 1),
    Home: 0,
    End: cards.length - 1,
  }[event.key]
  if (next === undefined) return
  event.preventDefault()
  cards[next]?.focus()
  cards[next]?.scrollIntoView({ block: 'nearest' })
}
