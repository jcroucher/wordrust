// Island (E06-08): on small screens, folds the main navigation behind a
// "Menu" button. Without JavaScript the navigation is simply always shown.
const nav = document.querySelector('.site-nav')
const list = nav?.querySelector(':scope > ul')
if (nav && list) {
  list.id = list.id || 'site-nav-list'
  const button = document.createElement('button')
  button.type = 'button'
  button.className = 'site-nav__toggle'
  button.textContent = 'Menu'
  button.setAttribute('aria-expanded', 'false')
  button.setAttribute('aria-controls', list.id)
  const set = (open) => {
    button.setAttribute('aria-expanded', String(open))
    nav.classList.toggle('site-nav--open', open)
  }
  button.addEventListener('click', () => set(button.getAttribute('aria-expanded') !== 'true'))
  nav.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && nav.classList.contains('site-nav--open')) {
      set(false)
      button.focus()
    }
  })
  nav.prepend(button)
  nav.classList.add('site-nav--enhanced')
  nav.dataset.island = 'ready'
}
