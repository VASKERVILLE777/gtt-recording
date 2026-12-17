//! Dibujos sobre el vídeo. Se guardan como trazos (no como píxeles) para que salgan nítidos a cualquier tamaño.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Forma {
    Lapiz,
    Flecha,
    Rectangulo,
    Circulo,
}

#[derive(Clone, PartialEq)]
pub struct Trazo {
    pub forma: Forma,
    pub puntos: Vec<[f32; 2]>, // de 0 a 1 dentro de la imagen original
    pub color: [u8; 3],
    pub grosor: f32, // fracción del alto de la imagen
    pub desde: i64,  // cuándo se ve (100 ns, en el tiempo del vídeo original)
    pub hasta: i64,
}

impl Trazo {
    pub fn visible(&self, t: i64) -> bool {
        (self.desde..self.hasta).contains(&t)
    }
    /// Líneas que forman el dibujo, midiendo en «altos de imagen» para que los círculos salgan redondos.
    pub fn lineas(&self, aspecto: f32) -> Vec<Vec<[f32; 2]>> {
        let p: Vec<[f32; 2]> = self.puntos.iter().map(|p| [p[0] * aspecto, p[1]]).collect();
        let (Some(&a), Some(&b)) = (p.first(), p.last()) else { return vec![] };
        match self.forma {
            Forma::Lapiz => vec![p],
            Forma::Rectangulo => vec![vec![a, [b[0], a[1]], b, [a[0], b[1]], a]],
            Forma::Circulo => {
                let (cx, cy) = ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0);
                let (rx, ry) = ((b[0] - a[0]).abs() / 2.0, (b[1] - a[1]).abs() / 2.0);
                let punto = |i: usize| {
                    let g = i as f32 / 64.0 * std::f32::consts::TAU;
                    [cx + rx * g.cos(), cy + ry * g.sin()]
                };
                vec![(0..=64).map(punto).collect()]
            }
            Forma::Flecha => {
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let largo = dx.hypot(dy);
                if largo < 1e-4 {
                    return vec![vec![a, b]];
                }
                let punta = (self.grosor * 5.0).min(largo * 0.6);
                let ala = |g: f32| {
                    let (s, c) = g.sin_cos();
                    let (ux, uy) = (-dx / largo * punta, -dy / largo * punta);
                    [b[0] + ux * c - uy * s, b[1] + ux * s + uy * c]
                };
                vec![vec![a, b], vec![ala(0.55), b, ala(-0.55)]]
            }
        }
    }
}

/// Zona de la imagen original que se conserva, de 0 a 1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Encuadre {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Encuadre {
    pub const TODO: Self = Self { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
}

/// Pinta los trazos en una imagen BGRA transparente del tamaño del vídeo final.
pub fn rasterizar(trazos: &[&Trazo], ancho: usize, alto: usize, aspecto: f32, e: &Encuadre) -> Vec<u8> {
    let mut img = vec![0u8; ancho * alto * 4];
    let escala_x = ancho as f32 / (e.w * aspecto);
    let escala_y = alto as f32 / e.h;
    let mut capa = vec![0u8; ancho * alto];
    for t in trazos {
        let radio = (t.grosor * escala_y / 2.0).max(0.75);
        let (mut x0, mut y0, mut x1, mut y1) = (ancho, alto, 0usize, 0usize);
        for linea in t.lineas(aspecto) {
            let p: Vec<[f32; 2]> =
                linea.iter().map(|p| [(p[0] - e.x * aspecto) * escala_x, (p[1] - e.y) * escala_y]).collect();
            let segmentos = p.windows(2).map(|s| (s[0], s[1]));
            let punto = (p.len() == 1).then(|| (p[0], p[0]));
            for (a, b) in segmentos.chain(punto) {
                let m = radio + 1.0;
                let lim = |v: f32, max: usize| v.clamp(0.0, max as f32) as usize;
                let (ax, bx) = (lim(a[0].min(b[0]) - m, ancho), lim(a[0].max(b[0]) + m + 1.0, ancho));
                let (ay, by) = (lim(a[1].min(b[1]) - m, alto), lim(a[1].max(b[1]) + m + 1.0, alto));
                (x0, y0, x1, y1) = (x0.min(ax), y0.min(ay), x1.max(bx), y1.max(by));
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let l2 = dx * dx + dy * dy;
                for y in ay..by {
                    for x in ax..bx {
                        let (px, py) = (x as f32 + 0.5 - a[0], y as f32 + 0.5 - a[1]);
                        let u = if l2 > 0.0 { ((px * dx + py * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                        let d = (px - u * dx).hypot(py - u * dy);
                        let c = ((radio + 0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                        let q = &mut capa[y * ancho + x];
                        *q = (*q).max(c);
                    }
                }
            }
        }
        for y in y0..y1 {
            for x in x0..x1 {
                let i = y * ancho + x;
                let c = std::mem::take(&mut capa[i]) as u32;
                if c == 0 {
                    continue;
                }
                // Cada trazo tapa a los anteriores.
                let q = &mut img[i * 4..i * 4 + 4];
                let bajo = q[3] as u32 * (255 - c) / 255;
                let total = c + bajo;
                for (k, v) in [t.color[2], t.color[1], t.color[0]].into_iter().enumerate() {
                    q[k] = ((v as u32 * c + q[k] as u32 * bajo) / total) as u8;
                }
                q[3] = total as u8;
            }
        }
    }
    img
}

#[cfg(test)]
mod pruebas {
    use super::*;
    fn trazo(forma: Forma, puntos: Vec<[f32; 2]>) -> Trazo {
        Trazo { forma, puntos, color: [255, 0, 0], grosor: 0.1, desde: 0, hasta: 10 }
    }
    #[test]
    fn pinta_donde_toca() {
        let t = trazo(Forma::Lapiz, vec![[0.1, 0.5], [0.9, 0.5]]);
        let img = rasterizar(&[&t], 200, 100, 2.0, &Encuadre::TODO);
        let px = |x: usize, y: usize| &img[(y * 200 + x) * 4..(y * 200 + x) * 4 + 4];
        assert_eq!(px(100, 50), [0, 0, 255, 255]);
        assert_eq!(px(100, 20), [0, 0, 0, 0]);
        // Con la mitad derecha del encuadre, la línea llega al borde izquierdo.
        let img = rasterizar(&[&t], 100, 100, 2.0, &Encuadre { x: 0.5, y: 0.0, w: 0.5, h: 1.0 });
        assert_eq!(img[(50 * 100) * 4 + 3], 255);
    }
    #[test]
    fn formas_y_tiempo() {
        assert_eq!(trazo(Forma::Flecha, vec![[0.0, 0.0], [0.5, 0.5]]).lineas(1.0).len(), 2);
        assert_eq!(trazo(Forma::Circulo, vec![[0.0, 0.0], [0.5, 0.5]]).lineas(1.0)[0].len(), 65);
        let t = trazo(Forma::Lapiz, vec![]);
        assert!(t.visible(0) && t.visible(9) && !t.visible(10));
        assert!(rasterizar(&[&t], 8, 8, 1.0, &Encuadre::TODO).iter().all(|x| *x == 0));
    }
}
