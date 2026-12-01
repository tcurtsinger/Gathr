import { useState } from 'react';
import { Switch } from '../components/Switch';
import { linksInGathr, setLinksInGathr } from '../links';
import { Row } from './Row';

/** Settings > General: whether a web link in a chat opens in the Browser tab. */
export function OpenLinks() {
  const [on, setOn] = useState(linksInGathr);
  return (
    <Row
      name={<span id="links-label">Open links in Gathr's browser</span>}
      line="Links open in the Browser tab instead of your default browser."
      lineId="links-line"
    >
      <Switch
        on={on}
        labelledBy="links-label"
        describedBy="links-line"
        onChange={(next) => {
          setLinksInGathr(next);
          setOn(next);
        }}
      />
    </Row>
  );
}
