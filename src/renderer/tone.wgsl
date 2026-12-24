// Between the light in the scene and the colors on screen.

// ACES filmic tone mapping (Narkowicz fit): HDR -> [0, 1].
fn tone_map(x: vec3<f32>) -> vec3<f32> {
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3(0.0), vec3(1.0));
}

// HDR light that tone maps to `x`, for what's drawn in display colors: the star
// images, and overlays.
fn undo_tone_map(x_in: vec3<f32>) -> vec3<f32> {
  let x = clamp(x_in, vec3(0.0), vec3(0.97));
  let a = 2.51 - 2.43 * x;
  let b = 0.03 - 0.59 * x;
  return (-b + sqrt(b * b + 4.0 * a * 0.14 * x)) / (2.0 * a);
}
