import { memo } from "react";

type Props = {
  due: number;
};

/** Shows one timer. */
export function TimerView({ due }: Props) {
  return <span>{due}</span>;
}

/** A list, wrapped in memo. */
export const TimerList = memo(function TimerList({ dues }: { dues: number[] }) {
  return <ul>{dues.map((d) => <TimerView due={d} />)}</ul>;
});
