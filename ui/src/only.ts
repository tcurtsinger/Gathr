/**
 * `?chat=<id>&only`: the page shows that one chat and nothing around it, for another computer's Gathr to draw in a
 * frame where its own chat goes. Null for the whole app.
 */
const address = new URLSearchParams(location.search);
export const onlyChat = address.has('only') ? (address.get('chat') ?? '') : null;
