// A kind of file chosen outside the Files page, shown when that page opens.
let category: string | null = null;

export const setCategory = (id: string) => void (category = id);

export function takeCategory() {
  const c = category;
  category = null;
  return c;
}
