/**
 * `?chat=<id>&only`: the page shows that one chat and nothing around it, for another computer's Gathr to draw in a
 * frame where its own chat goes. Null for the whole app.
 */
const address = new URLSearchParams(location.search);
export const onlyChat = address.has('only') ? (address.get('chat') ?? '') : null;
/** `&buttons`: the frame's window draws its own three buttons over the top line's right end, which leaves room. */
export const framedButtons = onlyChat !== null && address.has('buttons');

// The window around the frame says where the top line's content may start (`{ gathr: 'room', left }`, RemoteChat): its
// sidebar's button, Back and Forward lie over the frame's left end only while its sidebar is closed. Heard from the
// page's first script on, so the message sent at the frame's load isn't missed.
if (onlyChat !== null)
  addEventListener('message', (e) => {
    if (e.source === parent && e.data?.gathr === 'room' && typeof e.data.left === 'number')
      document.documentElement.style.setProperty('--framed-left', `${e.data.left}px`);
  });
