/* Progressive enhancement only. All mutations also work as ordinary HTML forms. */
document.addEventListener('DOMContentLoaded', () => {
  const toggle = document.querySelector('.mobile-menu-toggle');
  const nav = document.querySelector('#workspace-nav');
  const closeMenu = () => { nav.classList.remove('is-open'); toggle.setAttribute('aria-expanded', 'false'); };
  toggle.addEventListener('click', () => {
    const open = nav.classList.toggle('is-open');
    toggle.setAttribute('aria-expanded', String(open));
  });
  document.addEventListener('keydown', event => {
    if (event.key === 'Escape' && nav.classList.contains('is-open')) { closeMenu(); toggle.focus(); }
  });
  const events = new EventSource('/events');
  const refresh = () => {
    const form = document.querySelector('#filters');
    if (form && window.htmx) htmx.ajax('GET', '/inbox?' + new URLSearchParams(new FormData(form)), {target:'#inbox'});
  };
  events.addEventListener('inbox-changed', refresh);
  document.body.addEventListener('inbox-changed', refresh);
  document.body.addEventListener('htmx:responseError', () => {
    const el = document.querySelector('#request-error');
    if (el) { el.hidden=false; el.textContent='The request failed. Refresh the page to check your session and try again.'; }
  });
  document.querySelectorAll('nav a').forEach(a => a.addEventListener('click', () => {
    document.querySelectorAll('nav a').forEach(x => x.classList.remove('active')); a.classList.add('active');
    closeMenu();
  }));
});
