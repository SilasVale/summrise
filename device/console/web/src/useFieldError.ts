import { useId } from "react";

/** The two ARIA attributes that tie a control to the sentence explaining its error. */
export type FieldErrorProps = {
  "aria-invalid"?: true;
  "aria-describedby"?: string;
};

/**
 * Ties a form control to the error sentence rendered for it.
 *
 * `id` goes on the error element and `props` is spread onto every control that sentence
 * describes: `aria-invalid` says the submitted value was refused, and `aria-describedby`
 * makes the sentence part of the control's accessible description instead of a paragraph
 * a screen reader only meets by accident.
 */
export function useFieldError(error: string | null | undefined): {
  id: string;
  invalid: boolean;
  props: FieldErrorProps;
} {
  const id = useId();
  const invalid = error !== null && error !== undefined && error !== "";
  return {
    id,
    invalid,
    props: invalid ? { "aria-invalid": true, "aria-describedby": id } : {}
  };
}
