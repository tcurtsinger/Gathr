// A made-up timer.
import { EventEmitter } from "events";

export enum State {
  Idle,
  Armed = 2,
}

/**
 * A timer.
 */
@sealed
export class Timer extends EventEmitter {
  private due: number;

  /** Fire it. */
  fire(/* now */ at: number): void {
    this.emit("fire", at);
  }
}

export function parse(x: string): number;
export function parse(x: string | number): number {
  return Number(x);
}

export default function (): Timer {
  return new Timer();
}

export namespace Wheel {
  export const size = 64;
}

declare module "events" {
  interface EventEmitter {
    extra(): void;
  }
}

const a = 1, b = 2;
