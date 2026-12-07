import { renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { useFieldError } from "./useFieldError";

describe("useFieldError", () => {
  it("leaves a control untouched while there is no error", () => {
    const { result } = renderHook(() => useFieldError(null));
    expect(result.current.invalid).toBe(false);
    expect(result.current.props).toEqual({});
  });

  it("treats an empty sentence as no error", () => {
    const { result } = renderHook(() => useFieldError(""));
    expect(result.current.invalid).toBe(false);
    expect(result.current.props).toEqual({});
  });

  it("marks the control invalid and points it at the error sentence", () => {
    const { result } = renderHook(() => useFieldError("Name is required"));
    expect(result.current.invalid).toBe(true);
    expect(result.current.id).toBeTruthy();
    expect(result.current.props).toEqual({
      "aria-invalid": true,
      "aria-describedby": result.current.id
    });
  });

  it("gives each field its own id", () => {
    const one = renderHook(() => useFieldError("first"));
    const two = renderHook(() => useFieldError("second"));
    expect(one.result.current.id).not.toBe(two.result.current.id);
  });
});
