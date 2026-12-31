#include <algorithm>
#include <cmath>
#include <cstdint>
#include <vector>
using namespace std;
using U = unsigned char;
struct V {
  double r, g, b;
  V operator+(V x) const { return {r + x.r, g + x.g, b + x.b}; }
  V operator*(double a) const { return {r * a, g * a, b * a}; }
};
double sat(double a) { return clamp(a, 0., 1.); }
double sq(double x) { return x * x; }
double glow(double x) { return exp(-x * x); }
V mix(V a, V b, double f) {
  f = sat(f);
  return a * (1 - f) + b * f;
}
V sky = {47, 240, 246}, iris = {147, 48, 224}, rose = {253, 57, 167},
  blush = {255, 136, 216}, ice = {146, 251, 255};
V spectrum(double t) {
  if (t < .42)
    return mix(sky, iris, t / .42);
  if (t < .7)
    return mix(iris, rose, (t - .42) / .28);
  return mix(rose, blush, (t - .7) / .30);
}
double ccx_noise(int i, int j) {
  uint32_t a = i * 14866309u + j * 4973u;
  a = (a ^ (a >> 16)) * 0x7feb352d;
  a = (a ^ (a >> 15)) * 0x846ca68b;
  return (a ^ (a >> 16)) / 4294967296.;
}
void put(U *p, V a) {
  p[0] = clamp(a.r, 0., 255.);
  p[1] = clamp(a.g, 0., 255.);
  p[2] = clamp(a.b, 0., 255.);
}
constexpr double PI = M_PI;

// Mode 1: a full-frame cinematic solar eclipse. Geometry is sampled once per
// 2 x 4 Braille subcell. `turn` is a continuous position modulo five, while
// `t` only animates surface turbulence, corona wisps, stars and the flare.
void eclipse_light(U *cells, int W, int H, double t, double turn) {
  if (W <= 0 || H <= 0)
    return;
  const double aspect = W / (H * 2.5);
  // Sun radius in half-heights, capped so it always fits narrow terminals.
  const double R = min(.63, .90 * aspect);
  double ph = fmod(turn, 5.0);
  if (ph < 0)
    ph += 5.0;
  // Moon centre displacement in sun radii. After ph = 3 the moon re-enters
  // from the left; the jump +2.15 -> -2.15 is invisible because occultation
  // is clipped to the solar disk.
  double d;
  if (ph <= 3.0) {
    if (ph < 1.0)
      d = .46 * ph;
    else if (ph < 2.0)
      d = .46 + .50 * (ph - 1.0);
    else
      d = .96 + 1.19 * (ph - 2.0);
  } else if (ph < 4.0) {
    d = -2.15 + 1.22 * (ph - 3.0);
  } else {
    d = -.93 + .93 * (ph - 4.0);
  }
  const double mx = d * R, RM = R * 1.002;
  const double overlap = sat((1.0 + RM / R - fabs(d)) / .08);
  const double rimW = max(.012, .55 / (2.0 * H));
  const double streakW = max(.010, .55 / (2.0 * H));
  double tot = sat(1.0 - fabs(d) / .20);
  tot *= tot;
  const double angD = -.70, xd = cos(angD) * R, yd = sin(angD) * R;
  const double rimMargin = min(max(.07 * R, 3.0 * rimW), .13 * R);
  const double rimRegion = R + rimMargin;
  static const double rayA[10] = {-2.92, -2.28, -1.78, -1.05, -.52,
                                  .12,   .62,   1.22,  1.92,  2.62};
  static const double rayW[10] = {.060, .110, .045, .080, .050,
                                  .130, .040, .070, .055, .100};
  static const double rayL[10] = {1.8, 3.2, 1.2, 2.6, 1.5,
                                  2.9, 1.1, 2.2, 1.6, 2.4};
  static const double rayS[10] = {.55, .82, .38, .70, .48,
                                  .90, .36, .62, .50, .75};
  static const int pos[8] = {0, 3, 1, 4, 2, 5, 6, 7};
  double ra[10], rw[10];
  for (int k = 0; k < 10; k++) {
    ra[k] = rayA[k] + .05 * sin(t * .41 + k * 1.7);
    rw[k] = rayW[k] * (.80 + .20 * sin(t * .57 + k * 2.3));
  }
  double exterior = sat((2.08 - fabs(d)) / .53);
  exterior = exterior * exterior * (3.0 - 2.0 * exterior);
  const double eshW = max(rimW, .010 * R);
  const V deep{3, 2, 9}, pink{255, 54, 190}, icy{130, 248, 255},
      lav{206, 154, 255}, white{255, 246, 255};

  for (int j = 0; j < H; j++)
    for (int i = 0; i < W; i++) {
      U *p = cells + 11 * (size_t(j) * W + i);
      double fgR = 0, fgG = 0, fgB = 0, fgW = 0;
      double bgR = 0, bgG = 0, bgB = 0;
      int mask = 0;
      for (int m = 0; m < 8; m++) {
        int u = i * 2 + (m & 1), v = j * 4 + (m >> 1);
        double X = ((u + .5) / W - 1.0) * aspect;
        double Y = (v + .5) / (2.0 * H) - 1.0;
        double r = hypot(X, Y), rn = r / R, theta = atan2(Y, X);
        double tcol = sat(.5 + .5 * X / R);
        double rnd = ccx_noise(u, v);
        double dm = hypot(X - mx, Y);
        bool inSun = r < R, inMoon = inSun && dm < RM;
        V bgSub = deep;
        double sR = 0, sG = 0, sB = 0, sW = 0, cover = 0;
        auto add = [&](V c, double k) {
          if (k <= .002)
            return;
          sR += c.r * k;
          sG += c.g * k;
          sB += c.b * k;
          sW += k;
          if (k > cover)
            cover = k;
        };

        if (inMoon) {
          bgSub = V{1, 0, 4};
        } else if (inSun) {
          // Luminous, turbulent pink-to-lavender photosphere.
          double nx = X / R, ny = Y / R;
          double w1 = sin(nx * 5.3 + ny * 7.1 + t * .62 +
                          1.3 * sin(nx * 3.1 - ny * 4.7 - t * .37));
          double w2 = sin(nx * 11.7 - ny * 9.3 - t * .91 +
                          1.1 * sin(nx * 7.9 + ny * 5.3 + t * .53));
          double w3 = sin(nx * 21.0 + ny * 17.0 + t * 1.19 + 1.5 * w1);
          double turb = sat(.50 + .26 * w1 + .15 * w2 + .09 * w3);
          double gran =
              .5 + .5 * sin(nx * 29.0 + ny * 23.0 + 2.2 * w1 - t * .72);
          double g = sat(.46 + .30 * ny - .18 * nx + .34 * (turb - .5));
          V surf = mix(mix(pink, lav, g), white, .10 + .20 * gran * turb);
          surf = surf * (.82 + .40 * turb + .10 * gran);
          add(surf, 1.15 + .25 * turb);
          bgSub = surf * .34 + mix(pink, icy, tcol) * (.05 + .08 * gran);
        }

        // Razor-bright chromosphere rim: pink on the left, icy cyan on the
        // right. The moon-limb arc supplies the inner rim at totality and
        // the occultation boundary during partial phases; the solar limb
        // takes over wherever it is not hidden behind the moon.
        double rimI = 0;
        double mrim = exp(-sq(fabs(dm - RM) / rimW)) * overlap;
        if (r < rimRegion) {
          mrim *= sat((rimRegion - r) / (.4 * rimMargin + 1e-9));
          rimI = max(rimI, mrim);
        }
        double srim = exp(-sq((r - R) / rimW)) *
                      sat((dm - RM) / min(1.5 * rimW, .10 * R));
        rimI = max(rimI, srim);

        if (!inSun) {
          double vfade = sat((1.0 - fabs(Y)) / .20);
          vfade = vfade * vfade * (3.0 - 2.0 * vfade);
          // Faint tilted dust nebula and sparse stars, never inside the disk.
          double bandCoord = Y * cos(.55) + X * sin(.55);
          double band = exp(-sq((bandCoord - .06) / .28));
          double wisps = .55 + .45 * sin(X * 3.1 + Y * 5.7 + t * .08) *
                                   sin(X * 7.3 - Y * 4.1 - t * .05 + 1.2);
          double neb =
              band * sat(wisps) * (.55 + .45 * sin(X * 1.7 - Y * 2.3 + .4));
          V dust = mix(V{34, 16, 62}, V{14, 42, 78},
                       sat(.5 + .5 * sin(X * 2.1 + Y * 1.3 + .7)));
          bgSub = bgSub + dust * (.26 * neb * vfade);
          double band2 = exp(-sq((bandCoord + .35) / .16));
          bgSub = bgSub + V{80, 26, 86} *
                              (.10 * band2 * vfade *
                               (.6 + .4 * sin(X * 5.0 - Y * 3.0 + t * .06)));
          if (r > R * 1.10) {
            double hs = ccx_noise(u + 137, v + 53);
            if (hs > .9925) {
              double tw =
                  .35 + .65 * sq(.5 + .5 * sin(t * (.7 + hs * 2.5) + hs * 390.0));
              double sb = (.22 + .78 * tw) * (hs - .9925) / .0075;
              V sc = mix(V{190, 240, 255}, V{255, 190, 240},
                         ccx_noise(u + 19, v + 71));
              add(sc, sb * 1.25);
            }
          }

          // Uneven, long wispy ray corona with animated filaments.
          double uu = rn - 1.0;
          double halo =
              (exp(-uu * 5.5) * .55 + exp(-uu * 1.8) * .18) * vfade;
          double rays = 0;
          for (int k = 0; k < 10; k++) {
            double da = theta - ra[k];
            if (da > PI)
              da -= 2.0 * PI;
            else if (da < -PI)
              da += 2.0 * PI;
            double ww = rw[k];
            if (fabs(da) > 2.5 * ww)
              continue;
            double ang = exp(-sq(da / ww));
            double fadeR = exp(-uu / rayL[k]) / (1.0 + .35 * uu);
            double fil =
                .58 + .42 * sin(uu * 8.5 - t * 1.4 + k * 2.1 +
                                1.6 * sin(da * 9.0 + t * .35 + k));
            double fine =
                .68 + .32 * sin(theta * 33.0 + uu * 5.0 + t * 1.1 + k * 1.9);
            rays += ang * fadeR * fil * fine * rayS[k];
          }
          double baseRay = (.35 + .28 * sin(theta * 4.0 + t * .33) +
                            .18 * sin(theta * 9.0 - t * .47 + 1.1)) *
                           exp(-uu * 3.4);
          double cor = (halo * .9 + rays * 1.55 + max(0.0, baseRay) * .55) *
                       sat((4.8 - rn) * .8) * vfade;
          V cb = mix(pink, icy, tcol);
          V cc = cb + white * (.22 * halo + .12 * sat(cor));
          add(cc, cor * 1.25);
          bgSub = bgSub + cb * (cor * .55 + halo * .35) +
                  white * (halo * halo * .10);
        }

        // The physical moon disk also hides corona, nebula and stars outside
        // the solar limb; fade this shadow away before the turn-3 side swap.
        if (!inSun && dm < RM && exterior > 0) {
          double keep = 1.0 - sat((RM - dm) / eshW) * exterior;
          if (keep < 1.0) {
            bgSub = mix(V{1, 0, 4}, bgSub, keep);
            cover *= keep;
            sR *= keep;
            sG *= keep;
            sB *= keep;
            sW *= keep;
          }
        }

        if (rimI > .01) {
          V rb = mix(pink, icy, tcol);
          V rc = mix(rb, white, .20 + .38 * sat(rimI));
          add(rc, rimI * 1.9);
          bgSub = bgSub + rb * (rimI * .62) + white * (rimI * rimI * .18);
        }

        // Tiny diamond flare on the upper-right limb with a local short
        // horizontal streak, confined to the neighbourhood of totality.
        if (tot > .002) {
          double dxF = X - xd, dyF = Y - yd;
          double core =
              exp(-sq(dxF / (.032 * R)) - sq(dyF / (.032 * R)));
          double dia = exp(-sq((fabs(dxF) + fabs(dyF)) / (.045 * R)));
          double spikeV =
              exp(-sq(dxF / (.009 * R))) * exp(-fabs(dyF) / (.14 * R));
          double spikeH =
              exp(-sq(dyF / (.009 * R))) * exp(-fabs(dxF) / (.18 * R));
          double flare =
              (1.5 * core + 1.2 * dia + .75 * spikeV + .55 * spikeH) * tot;
          double streak =
              exp(-sq((Y - yd) / streakW)) *
              exp(-sq((X - xd) / (.22 * R))) * tot;
          V fc = mix(white, icy, .28) + pink * .10;
          add(fc, flare * 1.8 + streak * 1.15);
          bgSub = bgSub + fc * (flare * .55 + streak * .42);
        }

        bgR += bgSub.r;
        bgG += bgSub.g;
        bgB += bgSub.b;
        if (cover > .075 && rnd < cover * 1.12) {
          mask |= 1 << pos[m];
          fgR += sR;
          fgG += sG;
          fgB += sB;
          fgW += sW;
        }
      }
      if (mask) {
        int code = 0x2800 + mask;
        p[0] = code & 255;
        p[1] = code >> 8;
        if (fgW > 1e-9)
          put(p + 4, V{fgR, fgG, fgB} * (1.0 / fgW));
      }
      put(p + 7, V{bgR * .125, bgG * .125, bgB * .125});
    }
}

extern "C" void ccx_light(U *cells, int W, int H, double t, double turn,
                          int mode) {
  if (mode == 1) {
    eclipse_light(cells, W, H, t, turn);
    return;
  }
  double aspect = W / (H * 2.5);
  for (int j = 0; j < H; j++)
    for (int i = 0; i < W; i++) {
      U *p = cells + 11 * (static_cast<std::size_t>(j) * W + i);
      V base = {double(p[7]), double(p[8]), double(p[9])}, fg{}, bg{};
      int mask = 0;
      double value = 0;
      for (int m = 0; m < 8; m++) {
        int u = i * 2 + (m & 1), v = j * 4 + (m >> 1);
        double x = (u + .5) / W - 1, y = (v + .5) / (H * 2.) - 1;
        double r = ccx_noise(u, v), k = 0;
        V a{}, h{};
        if (mode == 0 || mode == 3) {
          // spectral folds. Height is parameterized along a moving ribbon.
          double phase = 1.25 * t, norm = (x + 1) * .5;
          for (int l = 0; l < 2; l++) {
            double z = phase * .56 + 2.6 * x + l * 2.5;
            double c = .29 * sin(z) + .17 * cos(4.7 * x - phase * .45 + 2 * l) +
                       .07 * sin(z * 2.1);
            if (mode == 3)
              c += .22 - .24 * x;
            double w = .08 + .42 * sq(sin(2.7 * x + phase * .31 + l * 2.4));
            double q = (y - c) / w;
            double g = glow((fabs(q) - 1.) * 3.1), inside = sat(1.06 - abs(q));
            double ray = .8 * sq(.5 + .5 * cos(37 * q + phase + 8 * x)) + .2;
            double lit = glow((q - .74) * 3.2) * .68 +
                         glow((q + 1.) * 10) * .9 + .42 * inside;
            V hue =
                spectrum(norm * .82 + .1 + .14 * sin(z * 2) + .09 * q - .1 * l);
            double brightness =
                (.52 + .52 * sq(sin(3.8 * x - phase * .85 + q))) *
                (1.0 - .26 * l);
            double intensity =
                brightness * (lit + ray * (g * .47 + .66 * sqrt(inside)));
            if (intensity > k)
              k = intensity, a = hue + ice * sat((intensity - .83) * .7);
            h = h +
                hue * ((.13 * lit + .06 * inside + .044 * glow((y - c) * 2)) *
                       brightness);
          }
          double fade = sat((1 - abs(y)) * 6);
          k *= fade;
          h = h * fade;
        } else {
          // Twisted optical facets, tilted in perspective
          double an = .45 * sin(.7 * t) + .42;
          double b = x * aspect * cos(an) + y * sin(an),
                 c = y * cos(an) - x * aspect * sin(an);
          double w = (.88 - abs(c)) * (c < -.2 ? .78 : 1.);
          if (c > -.2)
            w = .53 * (.88 - c) / 1.08;
          double z = .6 * t + 1.6 * c;
          if (w > 0) {
            for (int n = 0; n < 7; n++) {
              double f = z + n * PI * 2 / 7, g = f + PI * 2 / 7;
              double lo = w * sin(f), hi = w * sin(g);
              if (lo > hi || b < lo || b > hi)
                continue;
              double q = (b - lo) / (hi - lo);
              double edge = glow(min(q, 1 - q) * 18) + glow((c + .2) * 50);
              a = spectrum(.55 + .36 * sin(f + .6) + .15 * c);
              h = a * (.14 + .17 * q + .13 * cos(f * 5));
              k = .24 + .18 * q + .17 * sin(f * 6) + .65 * edge +
                  .32 * sq(cos(q * 16)) + .43 * glow((c - q * .22 + .19) * 8);
              a = a + ice * (.35 * edge);
            }
          }
          double line = sqrt(sq(b / 1.08) + sq((c + .06) / .245));
          if (abs(line - 1) < .037 && (c > -.06 || k == 0)) {
            a = mix(sky, rose, .5 + b * .46);
            k = .85;
          }
          h = h + iris * (.14 * glow((line - 1) * 3));
        }
        double star = ccx_noise(u + 11, v + 82);
        if (k < .05 && star > .990) {
          k = .17 + .79 * sq(.5 + .5 * sin(2 * t + r * 30));
          a = mix(ice, rose, r);
        }
        bg = bg + h * (1. / 8);
        if (k > .08 && r < k * 1.16) {
          int pos[] = {0, 3, 1, 4, 2, 5, 6, 7};
          mask |= 1 << pos[m];
          double lum = sat(k * .84 + .28);
          fg = fg + a * (lum * k);
          value += k;
        }
      }
      if (mask) {
        int code = 0x2800 + mask;
        p[0] = code & 255;
        p[1] = code >> 8;
        put(p + 4, fg * (1 / value));
      }
      put(p + 7, base + bg * .77);
    }
}
// An inclined, differentially rotating ring system. All geometry is sampled
// at the terminal's 2 x 4 Braille subcells, never at video resolution.
V aqua{64, 244, 251}, pink{255, 64, 167}, purple{150, 60, 242},
    pale{235, 208, 255};

namespace {
// ---------------------------------------------------------------------------
// Sakura (kind 4) and DNA (kind 5) are rasterized straight onto the terminal's
// 2 x 4 Braille subcell lattice. Coordinates: fx is a fraction of the half
// width (-1 = left edge, 1 = right edge), yy is "up" in half-heights (-1 is the
// bottom edge, 1 the top). Horizontal lengths are converted to y units with
// P = W / (2H), the half-width measured in half-heights, so blossoms, tubes and
// nodes stay round on every terminal size.
// ---------------------------------------------------------------------------
inline float sx_at(int u, int W, float P) {
  return ((float(u) + 0.5f) / float(W) - 1.f) * P;
}
inline float sy_at(int v, int H) {
  return (float(v) + 0.5f) / float(2 * H) - 1.f;
}
inline void over_buf(float *p, const V &c, float a) {
  if (a <= 0.f)
    return;
  if (a > 1.f)
    a = 1.f;
  float ia = 1.f - a;
  p[0] = p[0] * ia + float(c.r) * a;
  p[1] = p[1] * ia + float(c.g) * a;
  p[2] = p[2] * ia + float(c.b) * a;
  p[3] = p[3] * ia + a;
}
inline void over_local(float &e0, float &e1, float &e2, float &ea, const V &c,
                       float a) {
  if (a <= 0.f)
    return;
  if (a > 1.f)
    a = 1.f;
  float ia = 1.f - a;
  e0 = e0 * ia + float(c.r) * a;
  e1 = e1 * ia + float(c.g) * a;
  e2 = e2 * ia + float(c.b) * a;
  ea = ea * ia + a;
}

// ------------------------------- Sakura -----------------------------------
struct SakuraSeg {
  float ax, ay, bx, by, ra, rb;
  unsigned char layer; // 0 fine twig, 1 wood
};
struct SakuraPuff {
  float fx, fy, r, tone, light;
  unsigned char layer;
};
struct SakuraTree {
  static constexpr int MAXSEG = 320, MAXPUF = 320;
  SakuraSeg seg[MAXSEG];
  int ns = 0;
  SakuraPuff puf[MAXPUF];
  int np = 0;
  void addSeg(float ax, float ay, float bx, float by, float ra, float rb,
              unsigned char layer) {
    if (ns < MAXSEG)
      seg[ns++] = {ax, ay, bx, by, ra, rb, layer};
  }
  void poly(const float *p, int n, unsigned char layer) {
    for (int i = 0; i + 1 < n; i++)
      addSeg(p[i * 3], p[i * 3 + 1], p[(i + 1) * 3], p[(i + 1) * 3 + 1],
             p[i * 3 + 2], p[(i + 1) * 3 + 2], layer);
  }
  void addPuff(float fx, float fy, float r, float tone, float light,
               unsigned char layer) {
    if (np < MAXPUF)
      puf[np++] = {fx, fy, r, tone, light, layer};
  }
};
inline float srnd(int k) { return float(ccx_noise(k * 41 + 7, k * 17 + 3)); }

// A blossom cluster: one broad mass plus satellite puffs on a golden-angle
// spiral, so every cluster has an irregular, hand-painted outline.
void s_cluster(SakuraTree &S, float x, float y, float R, int seed, int layer,
               int count) {
  float a0 = srnd(seed * 19 + 13) * 6.283f;
  for (int k = 0; k < count; k++) {
    float a = a0 + float(k) * 2.39996f + srnd(seed + k * 5) * 1.2f;
    float rad = k == 0 ? 0.f : R * (0.42f + 0.38f * srnd(seed * 3 + k * 2 + 1));
    float px = x + cosf(a) * rad * 1.12f;
    float py = y + sinf(a) * rad * 0.82f;
    float pr = R * (k == 0 ? 1.f : 0.58f + 0.24f * srnd(seed * 5 + k * 3 + 2));
    S.addPuff(px, py, pr, srnd(seed * 11 + k * 7), srnd(seed * 13 + k * 5 + 4),
              (unsigned char)layer);
  }
}

// A curved twig with puffs along its outer half, a terminal cluster and an
// optional secondary fork. Radii are expressed in y units, angles in layout
// space (so a wide terminal spreads the canopy, a narrow one keeps it upright).
void s_twig(SakuraTree &S, float x, float y, float ang, float len, float curl,
            float r0, int seed, int depth) {
  const int n = 4;
  float ax = x, ay = y, ar = r0;
  float a0 = ang + (srnd(seed * 2 + 11) - 0.5f) * 0.28f;
  float bx = x, by = y, ba = a0;
  for (int i = 1; i <= n; i++) {
    float s = (float(i) - 0.45f) / float(n);
    float th = a0 + curl * s * s + (srnd(seed * 23 + i * 7) - 0.5f) * 0.24f * s;
    float step = len / float(n) * (i == n ? 0.84f : 1.06f);
    float nx = ax + cosf(th) * step, ny = ay + sinf(th) * step;
    float nr = r0 * (1.f - 0.72f * float(i) / float(n));
    S.addSeg(ax, ay, nx, ny, ar, nr, (unsigned char)(depth == 0 ? 1 : 0));
    ax = nx;
    ay = ny;
    ar = nr;
    if (i == 2) {
      bx = nx;
      by = ny;
      ba = th;
    }
    if (i == 2 || i == 3) {
      float side = (i == 2 ? 1.f : -1.f);
      float ux = -sinf(th) * side, uy = cosf(th) * side;
      float rr = 0.075f + 0.050f * srnd(seed + i * 9);
      s_cluster(S, ax + ux * len * 0.10f, ay + uy * len * 0.10f, rr,
                seed * 3 + i * 5, 1, 1);
    }
  }
  float tipr = 0.120f + 0.060f * srnd(seed * 7 + 3);
  s_cluster(S, ax + cosf(a0 + curl) * 0.025f, ay + sinf(a0 + curl) * 0.025f,
            tipr, seed * 5 + 1, 1, 3);
  if (depth == 0 && srnd(seed * 29 + 5) > 0.44f) {
    float side = srnd(seed * 31 + 2) > 0.5f ? 1.f : -1.f;
    s_twig(S, bx, by, ba + side * 0.85f, len * 0.56f,
           curl * 0.45f + side * 0.25f, r0 * 0.55f, seed * 13 + 7, 1);
  }
}

// Hand-tuned asymmetric cherry tree. Root at fx = -0.40 (bottom-left-ish),
// trunk forks at (-0.33, -0.10); limbs sweep right (A), up (B), left (C),
// upper-left (D), upper-right (E) and mid-right (F).
void build_sakura(SakuraTree &S) {
  static const float trunk[] = {
      -0.400f, -1.04f, 0.112f, -0.415f, -0.93f, 0.086f, -0.468f, -0.79f,
      0.074f,  -0.462f, -0.64f, 0.066f,  -0.398f, -0.50f, 0.060f,  -0.342f,
      -0.36f,  0.054f,  -0.350f, -0.22f, 0.050f,  -0.330f, -0.11f, 0.049f};
  S.poly(trunk, 8, 1);
  static const float rootL[] = {-0.420f, -0.95f, 0.082f, -0.495f, -1.00f,
                                0.050f,  -0.555f, -1.06f, 0.018f};
  static const float rootR[] = {-0.415f, -0.95f, 0.080f, -0.335f, -1.00f,
                                0.046f,  -0.270f, -1.05f, 0.018f};
  S.poly(rootL, 3, 1);
  S.poly(rootR, 3, 1);
  static const float limbA[] = {
      -0.330f, -0.100f, 0.046f, -0.205f, -0.010f, 0.041f, -0.045f,
      0.070f,  0.035f,  0.135f,  0.132f,  0.029f, 0.335f,  0.172f,
      0.024f,  0.535f,  0.184f,  0.019f,  0.715f,  0.165f, 0.014f,
      0.865f,  0.110f,  0.010f};
  static const float limbB[] = {
      -0.330f, -0.100f, 0.045f, -0.292f, 0.050f,  0.041f, -0.228f,
      0.205f,  0.036f,  -0.142f, 0.365f,  0.031f, -0.060f, 0.525f,
      0.026f,  0.000f,  0.680f,  0.020f,  0.055f,  0.810f, 0.013f,
      0.110f,  0.875f,  0.008f};
  static const float limbC[] = {
      -0.330f, -0.100f, 0.041f, -0.430f, 0.020f,  0.036f, -0.545f,
      0.125f,  0.031f,  -0.665f, 0.225f,  0.025f, -0.765f, 0.320f,
      0.019f,  -0.820f, 0.410f,  0.013f, -0.800f, 0.480f, 0.008f};
  static const float limbD[] = {
      -0.228f, 0.205f,  0.029f, -0.315f, 0.305f,  0.026f, -0.395f,
      0.405f,  0.022f,  -0.448f, 0.520f,  0.017f, -0.445f, 0.635f,
      0.012f,  -0.392f, 0.720f,  0.008f};
  static const float limbE[] = {
      -0.045f, 0.070f,  0.027f, 0.045f,  0.195f,  0.024f, 0.140f,
      0.325f,  0.020f,  0.235f,  0.450f,  0.016f, 0.330f, 0.570f,
      0.012f,  0.430f,  0.690f,  0.008f, 0.540f,  0.760f, 0.006f};
  static const float limbF[] = {
      0.335f, 0.172f, 0.021f, 0.400f, 0.255f, 0.017f, 0.490f,
      0.320f, 0.013f, 0.600f, 0.350f, 0.009f, 0.710f, 0.330f, 0.006f};
  const float *limbs[] = {limbA, limbB, limbC, limbD, limbE, limbF};
  const int limbN[] = {8, 8, 7, 6, 7, 5};
  for (int l = 0; l < 6; l++)
    S.poly(limbs[l], limbN[l], 1);
  struct Launch {
    int limb, v, side;
    float spread, len, curl, r;
    int seed;
  };
  static const Launch launches[] = {
      {0, 2, 1, 1.05f, 0.26f, -0.65f, 0.020f, 11},
      {0, 3, -1, 0.70f, 0.20f, -0.45f, 0.016f, 12},
      {0, 3, 1, 1.10f, 0.28f, -0.75f, 0.021f, 13},
      {0, 4, -1, 0.85f, 0.17f, -0.45f, 0.014f, 14},
      {0, 4, 1, 1.15f, 0.30f, -0.80f, 0.021f, 15},
      {0, 5, 1, 0.95f, 0.24f, -0.70f, 0.018f, 16},
      {0, 6, -1, 0.90f, 0.22f, -0.50f, 0.015f, 17},
      {1, 2, -1, 0.78f, 0.27f, -0.55f, 0.021f, 21},
      {1, 3, -1, 0.80f, 0.26f, -0.55f, 0.019f, 22},
      {1, 4, -1, 0.85f, 0.22f, -0.60f, 0.017f, 23},
      {1, 4, 1, 0.82f, 0.22f, 0.45f, 0.017f, 24},
      {1, 5, 1, 0.70f, 0.19f, 0.45f, 0.014f, 25},
      {1, 5, -1, 0.78f, 0.17f, -0.50f, 0.014f, 26},
      {2, 2, 1, 0.95f, 0.21f, 0.35f, 0.019f, 31},
      {2, 3, -1, 0.82f, 0.20f, -0.55f, 0.017f, 32},
      {2, 4, 1, 0.70f, 0.13f, 0.35f, 0.014f, 33},
      {2, 5, -1, 0.85f, 0.17f, -0.30f, 0.012f, 34},
      {3, 2, 1, 0.90f, 0.21f, 0.35f, 0.017f, 41},
      {3, 3, -1, 0.80f, 0.22f, -0.50f, 0.016f, 42},
      {3, 4, 1, 0.62f, 0.12f, 0.15f, 0.012f, 43},
      {4, 2, 1, 0.85f, 0.21f, 0.30f, 0.017f, 51},
      {4, 3, -1, 0.85f, 0.22f, -0.45f, 0.016f, 52},
      {4, 4, -1, 0.80f, 0.20f, -0.35f, 0.014f, 53},
      {4, 4, 1, 0.80f, 0.18f, 0.40f, 0.014f, 54},
      {4, 5, -1, 0.85f, 0.16f, -0.35f, 0.011f, 55},
      {5, 2, 1, 0.85f, 0.20f, 0.30f, 0.015f, 61},
      {5, 3, -1, 0.80f, 0.17f, -0.35f, 0.013f, 62},
  };
  for (const Launch &l : launches) {
    const float *P = limbs[l.limb];
    int n = limbN[l.limb], v = l.v;
    int i0 = v > 0 ? v - 1 : 0, i1 = v + 1 < n ? v + 1 : n - 1;
    float ba = atan2f(P[i1 * 3 + 1] - P[i0 * 3 + 1], P[i1 * 3] - P[i0 * 3]);
    float ang = ba + float(l.side) * (l.spread + (srnd(l.seed * 3 + 1) - 0.5f) * 0.25f);
    float r = min(l.r, P[v * 3 + 2] * 0.85f);
    s_twig(S, P[v * 3], P[v * 3 + 1], ang, l.len, l.curl, r, l.seed, 0);
  }
  // Blossom masses riding the outer half of every limb.
  for (int l = 0; l < 6; l++) {
    for (int v = (l == 3 || l == 5 ? 3 : 4); v < limbN[l] - 1; v++) {
      float R = 0.100f + 0.035f * srnd(l * 53 + v * 7 + 2);
      s_cluster(S, limbs[l][v * 3], limbs[l][v * 3 + 1], R,
                l * 19 + v * 11 + 3, 1, 2);
    }
  }
}

// One blossom puff. Subtle per-puff angle wobble plus petal grain keeps the
// mass fluffy instead of a flat disc; moonlight comes from the crescent at
// fx = -0.70, yy = 0.80 (upper left).
void sakura_puff(std::vector<float> &buf, int W, int H, float P, float fx,
                 float yy, float r, float tone, float light, float alphaScale,
                 bool back, int seed) {
  const int U0 = 2 * W, V0 = 4 * H;
  float cx = fx * P, cy = -yy, ext = r * 1.30f;
  int u0 = max(0, int(floorf(((cx - ext) / P + 1.f) * float(W) - 0.5f)));
  int u1 = min(U0 - 1, int(ceilf(((cx + ext) / P + 1.f) * float(W) - 0.5f)));
  int v0 = max(0, int(floorf((cy - ext + 1.f) * float(2 * H) - 0.5f)));
  int v1 = min(V0 - 1, int(ceilf((cy + ext + 1.f) * float(2 * H) - 0.5f)));
  if (u0 > u1 || v0 > v1 || r <= 0.f)
    return;
  float lvx = -0.70f * P - cx, lvy = -0.80f - cy;
  float ll = sqrtf(lvx * lvx + lvy * lvy);
  if (ll < 0.05f) {
    lvx = -0.55f;
    lvy = -0.83f;
    ll = 1.f;
  }
  float lx = lvx / ll, ly = lvy / ll, ph = float(seed) * 0.6180339f;
  for (int v = v0; v <= v1; v++) {
    float y = sy_at(v, H), dy = y - cy;
    for (int u = u0; u <= u1; u++) {
      float x = sx_at(u, W, P), dx = x - cx;
      float d2 = dx * dx + dy * dy;
      if (d2 > ext * ext)
        continue;
      float rnd = float(ccx_noise(u * 3 + seed * 7 + 5, v * 5 + seed * 11 + 1));
      float *s = &buf[(size_t(v) * U0 + u) * 4];
      if (back) {
        float q = sqrtf(d2) / r;
        float a = sat((1.05f - q) * 1.9f) * alphaScale * (0.55f + 0.45f * rnd);
        if (a < 0.004f)
          continue;
        V c = mix(V{90, 38, 114}, V{214, 90, 160}, 0.25f + 0.5f * tone) *
              (0.52f + 0.48f * light);
        over_buf(s, c, a);
        continue;
      }
      float ang = atan2f(dy, dx);
      float wob = 0.80f + 0.18f * sinf(ang * 3.f + ph) +
                  0.07f * sinf(ang * 5.f - ph * 1.7f);
      float q = sqrtf(d2) / (r * wob);
      if (q >= 1.22f)
        continue;
      float edge = sat((1.03f - q) * 2.7f);
      float g1 = sinf(x * 61.f + ph * 1.3f) * sinf(y * 49.f - ph * 0.8f);
      float g2 = sinf((x + y) * 97.f + ph * 2.1f);
      float grain = 0.52f + 0.30f * g1 + 0.16f * g2;
      float a = sat(edge * (0.18f + 0.34f * grain + 0.16f * rnd + 0.08f * light) *
                    alphaScale);
      if (a < 0.004f)
        continue;
      float nx = dx / r, ny = dy / r;
      float lit = sat(0.50f + 0.62f * (nx * lx + ny * ly));
      float tonev = sat(tone + (grain - 0.52f) * 0.30f);
      V base = tonev < 0.5f
                   ? mix(V{232, 52, 136}, V{252, 104, 182}, tonev * 2.f)
                   : mix(V{252, 104, 182}, V{255, 186, 226}, (tonev - 0.5f) * 2.f);
      float sh = 0.66f + 0.40f * lit + 0.16f * q + 0.22f * (light - 0.5f) +
                 0.22f * (grain - 0.5f);
      V col = base * sat(sh) +
              V{255, 224, 242} *
                  sat(0.10f + 0.55f * (lit * (0.45f + 0.4f * q) + 0.30f * grain - 0.52f));
      over_buf(s, col, a);
    }
  }
}

void sakura_seg(std::vector<float> &buf, int W, int H, float P, float ax, float ay,
                float bx, float by, float ra, float rb, unsigned char layer,
                float alphaScale, float widthScale) {
  const int U0 = 2 * W, V0 = 4 * H;
  float pax = ax * P, pay = -ay, pbx = bx * P, pby = -by;
  float dx = pbx - pax, dy = pby - pay;
  float len2 = dx * dx + dy * dy, inv = len2 > 1e-9f ? 1.f / len2 : 0.f;
  float rmax = max(ra, rb) * widthScale * 1.28f + 0.014f;
  float X0 = min(pax, pbx) - rmax, X1 = max(pax, pbx) + rmax;
  float Y0 = min(pay, pby) - rmax, Y1 = max(pay, pby) + rmax;
  int u0 = max(0, int(floorf((X0 / P + 1.f) * float(W) - 0.5f)));
  int u1 = min(U0 - 1, int(ceilf((X1 / P + 1.f) * float(W) - 0.5f)));
  int v0 = max(0, int(floorf((Y0 + 1.f) * float(2 * H) - 0.5f)));
  int v1 = min(V0 - 1, int(ceilf((Y1 + 1.f) * float(2 * H) - 0.5f)));
  if (u0 > u1 || v0 > v1)
    return;
  float freq = sqrtf(len2) * 74.f;
  V bark{46, 23, 56}, barkD{32, 16, 46}, rim{226, 140, 190}, rimD{128, 64, 122};
  for (int v = v0; v <= v1; v++) {
    float y = sy_at(v, H), py = y - pay;
    for (int u = u0; u <= u1; u++) {
      float x = sx_at(u, W, P), px = x - pax;
      float t = sat((px * dx + py * dy) * inv);
      float cx = px - dx * t, cy = py - dy * t;
      float rr = (ra + (rb - ra) * t) * widthScale;
      float q = sqrtf(cx * cx + cy * cy) / max(rr, 1e-4f);
      if (q > 1.32f)
        continue;
      float rnd = float(ccx_noise(u * 7 + 3, v * 11 + 5));
      float body = sat((1.10f - q) * 3.4f) * (0.86f + 0.20f * rnd);
      float a = sat(body) * alphaScale;
      if (a < 0.004f)
        continue;
      float nx = cx / max(rr, 1e-4f), ny = cy / max(rr, 1e-4f);
      float lit = sat(0.50f - 0.58f * nx - 0.44f * ny);
      float grain = 0.5f + 0.5f * sinf(t * freq + nx * 3.f + rnd * 2.f);
      V col = mix(layer == 0 ? barkD : bark, layer == 0 ? rimD : rim,
                  sat(powf(lit, 2.2f) * 0.78f + 0.16f * (grain - 0.5f)));
      if (layer == 0)
        col = col * 0.82f;
      if (alphaScale < 0.9f)
        col = mix(col, rimD, 0.28f);
      over_buf(&buf[(size_t(v) * U0 + u) * 4], col, a);
    }
  }
}

struct PetalState {
  float x, y, rx, ry, rot;
};
// Breeze clock: t is the idle clock, every page turn adds 11 seconds of wind.
// Both axes wrap in a margin wholly outside the lit area, so the wrap-around
// never pops on screen.
PetalState petal_state(int k, float tt, float P) {
  float s1 = srnd(1000 + k * 17), s2 = srnd(1001 + k * 17);
  float s3 = srnd(1002 + k * 17), s4 = srnd(1003 + k * 17);
  float span = 2.f * P + 0.26f;
  float speed = 0.050f + 0.085f * s1;
  // Integral of a gusting wind: 0.70 - 0.20 cos(0.46 tt) - 0.08 cos(1.13 tt).
  float G = 0.70f * tt - 0.42f * cosf(0.46f * tt + 0.6f) -
            0.07f * cosf(1.13f * tt + 2.1f);
  float flutter = tt * (0.55f + 0.5f * s3) + s4 * 6.283f;
  float xs = -P - 0.13f + s2 * span + speed * G +
             0.10f * sinf(flutter * 0.9f + s1 * 6.28f) +
             0.035f * sinf(flutter * 2.3f + s3 * 6.28f);
  float uu = fmodf(xs + P + 0.13f, span);
  if (uu < 0.f)
    uu += span;
  float vs = -1.13f + s1 * 2.26f +
             (0.045f + 0.060f * s3) * (0.82f * tt + 0.09f * sinf(0.63f * tt + float(k)));
  float vv = fmodf(vs + 1.13f, 2.26f);
  if (vv < 0.f)
    vv += 2.26f;
  PetalState p;
  p.x = -P - 0.13f + uu;
  p.y = -1.13f + vv;
  p.rx = 0.040f + 0.022f * s4;
  p.ry = 0.019f + 0.010f * s2;
  p.rot = flutter * 1.15f + 1.7f * s2;
  return p;
}

void sakura_petal(std::vector<float> &buf, int W, int H, float P,
                  const PetalState &ps, V deep, V tip, float alpha) {
  const int U0 = 2 * W, V0 = 4 * H;
  float ext = max(ps.rx, ps.ry) * 1.12f;
  int u0 = max(0, int(floorf(((ps.x - ext) / P + 1.f) * float(W) - 0.5f)));
  int u1 = min(U0 - 1, int(ceilf(((ps.x + ext) / P + 1.f) * float(W) - 0.5f)));
  int v0 = max(0, int(floorf((ps.y - ext + 1.f) * float(2 * H) - 0.5f)));
  int v1 = min(V0 - 1, int(ceilf((ps.y + ext + 1.f) * float(2 * H) - 0.5f)));
  if (u0 > u1 || v0 > v1)
    return;
  float cs = cosf(ps.rot), sn = sinf(ps.rot);
  for (int v = v0; v <= v1; v++) {
    float y = sy_at(v, H), dy = y - ps.y;
    for (int u = u0; u <= u1; u++) {
      float x = sx_at(u, W, P), dx = x - ps.x;
      float ex = dx * cs + dy * sn, ey = -dx * sn + dy * cs;
      float qx = ex / ps.rx, qy = ey / ps.ry;
      float q = sqrtf(qx * qx + qy * qy);
      if (q > 1.18f)
        continue;
      float a = sat((1.03f - q) * 2.4f) * alpha;
      if (a < 0.004f)
        continue;
      V col = mix(deep, tip, sat(0.45f + 0.50f * qx));
      over_buf(&buf[(size_t(v) * U0 + u) * 4], col, a);
    }
  }
}

// Night sky over a distant hill, with a crescent moon at the upper left and
// a sparse field of twinkling stars. Evaluated once per cell for the backdrop.
V sakura_sky(float x, float y, float fx, float P, double t, float tt, int i,
             int j) {
  V c = mix(V{7, 4, 19}, V{21, 9, 40}, sat((y + 1.f) * 0.78f));
  c = c + V{62, 21, 66} * (0.58 * sat((y - 0.02f) * 0.95f));
  float mx = -0.70f * P, my = -0.80f, mr = 0.100f;
  float dx = x - mx, dy = y - my;
  float dm = sqrtf(dx * dx + dy * dy);
  c = c + V{255, 120, 190} * (0.18 * glow(double(dm - mr) * 4.2)) +
      V{118, 68, 186} * (0.15 * glow(double(dm - mr) * 1.9)) +
      V{120, 70, 180} * (0.08 * glow(double(dm) * 1.1));
  float cutx = dx - 0.052f, cuty = dy + 0.038f;
  float cut = sqrtf(cutx * cutx + cuty * cuty);
  float disc = sat((mr - dm) * 80.f + 0.5f);
  float bite = sat((mr * 0.93f - cut) * 80.f + 0.5f);
  float mm = disc * (1.f - bite);
  if (mm > 0.001f) {
    V moon = mix(V{255, 228, 238}, V{255, 190, 214},
                 sat(0.5f + 0.5f * (dx - dy) / mr));
    float maria = 0.90f + 0.10f * sinf(dx * 88.f + 0.7f) * sinf(dy * 71.f - 0.4f);
    c = mix(c, moon * maria, mm * 0.97f);
  }
  double hs = ccx_noise(i * 5 + 17, j * 7 + 31);
  if (hs > 0.972 && mm < 0.15f) {
    double tw = 0.35 + 0.65 * sq(0.5 + 0.5 * sin(t * (0.8 + hs * 2.2) + hs * 380.0));
    float sb = float((0.16 + 0.62 * tw) * (hs - 0.972) / 0.028);
    c = c + mix(aqua, blush, float(ccx_noise(i + 3, j + 9))) *
                (sb * (1.f - sat((y + 0.55f) * 1.7f)));
  }
  float cn = sinf(fx * 2.6f + y * 5.2f + tt * 0.035f + 0.8f) +
             0.55f * sinf(fx * 5.3f - y * 8.1f + 1.3f - tt * 0.021f) +
             0.5f * sinf(fx * 1.3f + 2.2f);
  float cloud = sat((cn - 0.45f) * 1.25f) * sat((0.55f - y) * 1.3f) *
                sat((y + 1.25f) * 2.2f);
  c = c + mix(purple, rose, 0.42f) * (0.16 * cloud);
  float ridge = -0.82f + 0.085f * sinf(fx * 2.1f + 0.7f) +
                0.05f * sinf(fx * 4.7f - 1.1f) + 0.13f * fx;
  float hd = y + ridge;
  if (hd > -0.012f) {
    float inside = sat(hd * 40.f + 0.15f);
    V ground = mix(V{26, 11, 42}, V{8, 4, 18}, sat(hd * 5.f + 0.25f));
    c = mix(c, ground, inside);
    c = c + mix(purple, rose, 0.35f) * (0.30 * glow(double(hd) * 26.0));
  }
  return c;
}

void sakura(U *cells, int W, int H, double t, double turn) {
  if (W <= 0 || H <= 0)
    return;
  const int U0 = 2 * W, V0 = 4 * H;
  const float P = float(W) / float(2 * H);
  const float tf = float(t), tt = tf + 0.85f * float(turn);
  SakuraTree T;
  build_sakura(T);
  std::vector<float> buf((size_t)U0 * size_t(V0) * 4, 0.f);

  // 1. Cool, soft blossom haze behind everything.
  for (int k = 0; k < T.np; k++) {
    const SakuraPuff &q = T.puf[k];
    if (q.layer == 1 && (k % 3) == 0) {
      float sway = 0.020f * sinf(tt * 0.9f + float(k) * 1.7f);
      sakura_puff(buf, W, H, P, q.fx + sway - 0.012f, q.fy + 0.012f, q.r * 1.42f,
                  q.tone, q.light, 0.62f, true, k * 13 + 7);
    }
  }
  // 2. Fine secondary twigs, then the trunk and main limbs.
  for (int k = 0; k < T.ns; k++) {
    const SakuraSeg &g = T.seg[k];
    if (g.layer == 0)
      sakura_seg(buf, W, H, P, g.ax, g.ay, g.bx, g.by, g.ra, g.rb, 0, 0.92f, 0.9f);
  }
  for (int k = 0; k < T.ns; k++) {
    const SakuraSeg &g = T.seg[k];
    if (g.layer == 1)
      sakura_seg(buf, W, H, P, g.ax, g.ay, g.bx, g.by, g.ra, g.rb, 1, 1.f, 1.f);
  }
  // 3. A few petals already drifting behind the branches.
  int np = 20 + int(P * 9.f);
  if (np > 44)
    np = 44;
  if (np < 18)
    np = 18;
  for (int k = 0; k < np; k++) {
    if (k % 4 != 0)
      continue;
    PetalState ps = petal_state(k, tt, P);
    sakura_petal(buf, W, H, P, ps, V{168, 62, 142}, V{236, 138, 200}, 0.62f);
  }
  // 4. Luminous foreground blossom clusters, swaying in the gusts.
  for (int k = 0; k < T.np; k++) {
    const SakuraPuff &q = T.puf[k];
    if (q.layer != 1)
      continue;
    float amp = 0.006f + 0.014f * sat(q.fy + 0.3f);
    float sway = amp * sinf(tt * 1.0f + float(k) * 1.7f) *
                 (0.6f + 0.4f * sinf(tt * 0.41f + 0.5f));
    float bob = 0.004f * sinf(tt * 0.8f + float(k) * 0.9f);
    sakura_puff(buf, W, H, P, q.fx + sway, q.fy + bob, q.r, q.tone, q.light,
                0.95f, false, k * 13 + 7);
  }
  // 5. A light dusting of outer twigs peeking through the blossom clouds.
  for (int k = 0; k < T.ns; k++) {
    const SakuraSeg &g = T.seg[k];
    if (g.layer == 1 && g.ra <= 0.030f && (g.ay + g.by) > 0.f)
      sakura_seg(buf, W, H, P, g.ax, g.ay, g.bx, g.by, g.ra, g.rb, 1, 0.50f, 0.55f);
  }
  // 6. Foreground petals.
  for (int k = 0; k < np; k++) {
    if (k % 4 == 0)
      continue;
    PetalState ps = petal_state(k, tt, P);
    sakura_petal(buf, W, H, P, ps, V{246, 92, 172}, V{255, 214, 236}, 0.92f);
  }

  static const int pos[] = {0, 3, 1, 4, 2, 5, 6, 7};
  for (int j = 0; j < H; j++) {
    for (int i = 0; i < W; i++) {
      U *p = cells + 11 * (size_t(j) * W + i);
      double fg[3] = {0.0, 0.0, 0.0}, avgE[3] = {0.0, 0.0, 0.0}, wsum = 0.0;
      int mask = 0;
      for (int m = 0; m < 8; m++) {
        int u = i * 2 + (m & 1), v = j * 4 + (m >> 1);
        const float *s = &buf[(size_t(v) * U0 + u) * 4];
        double a = s[3];
        avgE[0] += s[0];
        avgE[1] += s[1];
        avgE[2] += s[2];
        if (a > 0.02 && ccx_noise(u * 5 + 3, v * 7 + 1) < a * 1.44) {
          mask |= 1 << pos[m];
          fg[0] += s[0];
          fg[1] += s[1];
          fg[2] += s[2];
          wsum += a;
        }
      }
      float xc = (float(i) + 0.5f) / float(W) * 2.f - 1.f;
      float yc = (float(j) + 0.5f) / float(H) * 2.f - 1.f;
      V bg = sakura_sky(xc * P, yc, xc, P, t, tt, i, j) +
             V{avgE[0], avgE[1], avgE[2]} * (0.30 / 8.0);
      if (mask) {
        int code = 0x2800 + mask;
        p[0] = code & 255;
        p[1] = code >> 8;
        if (wsum > 1e-9)
          put(p + 4, V{fg[0], fg[1], fg[2]} * (1.0 / wsum));
      }
      put(p + 7, bg);
    }
  }
}

// --------------------------------- DNA ------------------------------------
// A horizontal double helix crossing the full width. Strand heights follow
// y = +/- AMPL * sin(phi), depth z = +/- cos(phi), phi = K x - (0.30 t + 4.35 turn).
// So t gives a slow idle turn and every +1 page turn advances the screw by
// 4.35 rad and slides the pattern 4.35 / K = 1.526 y-units to the right.
// Rungs sit at phase multiples of pi/5, base nodes are shaded spheres at their
// strand ends. Everything is evaluated analytically per Braille subsample.
void dna(U *cells, int W, int H, double t, double turn) {
  if (W <= 0 || H <= 0)
    return;
  const float P = float(W) / float(2 * H);
  const float K = 2.85f, AMPL = 0.44f, STEP = 0.62831853f;
  const float R0 = 0.060f, RN = 0.062f;
  const double tt = t;
  const float om = 0.30f * float(t) + 4.35f * float(turn);
  const V cyD{8, 104, 156}, cyM{40, 200, 240}, cyB{142, 252, 255},
      cyW{228, 255, 255};
  const V pkD{126, 20, 96}, pkM{246, 62, 172}, pkB{255, 160, 222},
      pkW{255, 232, 246};
  const V violet{152, 102, 244}, shadow{46, 30, 88};
  static const int pos[] = {0, 3, 1, 4, 2, 5, 6, 7};

  for (int j = 0; j < H; j++) {
    for (int i = 0; i < W; i++) {
      U *p = cells + 11 * (size_t(j) * W + i);
      double fgE[3] = {0.0, 0.0, 0.0}, glowAvg[3] = {0.0, 0.0, 0.0}, wsum = 0.0;
      int mask = 0;
      for (int m = 0; m < 8; m++) {
        int u = i * 2 + (m & 1), v = j * 4 + (m >> 1);
        float x = sx_at(u, W, P), y = sy_at(v, H);
        float phi = K * x - om;
        float sn = sinf(phi), cz = cosf(phi);
        float e0 = 0.f, e1 = 0.f, e2 = 0.f, ea = 0.f;
        float h0 = 0.f, h1 = 0.f, h2 = 0.f;

        // Nearest rung, and the two base nodes attached to its ends.
        int rm = int(floorf((K * x - om) / STEP + 0.5f));
        float phm = float(rm) * STEP;
        float sm = (phm + om) / K;
        float s_m = sinf(phm), c_m = cosf(phm);
        float dxr = x - sm;
        float ylim = AMPL * fabsf(s_m);
        float inr = sat((ylim - fabsf(y)) * 30.f + 0.5f);

        if (inr > 0.f && fabsf(dxr) < 0.12f) {
          float wr = 0.024f + 0.007f * fabsf(c_m);
          float core = expf(-(dxr * dxr) / (wr * wr));
          float halo = expf(-(dxr * dxr) / (0.070f * 0.070f));
          // 0 at the cyan strand end, 1 at the pink strand end.
          float g = sat(0.5f - 0.5f * y * (s_m >= 0.f ? 1.f : -1.f) /
                                   max(ylim, 0.02f));
          V rg = g < 0.5f ? mix(cyB, violet, g * 2.f)
                          : mix(violet, pkB, (g - 0.5f) * 2.f);
          float bR = 0.70f + 0.30f * expf(-(y * y) / (0.09f * 0.09f));
          V rc = rg * bR;
          over_local(e0, e1, e2, ea, rc, core * inr * 0.94f);
          float hg = halo * inr * 0.34f;
          h0 += float(rc.r) * hg;
          h1 += float(rc.g) * hg;
          h2 += float(rc.b) * hg;
        }

        // Two sinuous strands and their shaded base nodes, far side first.
        // Each node is laid over its own strand and under the nearer strand.
        for (int pass = 0; pass < 2; pass++) {
          bool cyan = (pass == 1) ? (cz >= 0.f) : (cz < 0.f);
          float z = (pass == 0) ? -fabsf(cz) : fabsf(cz);
          float fz = sat(0.5f + 0.5f * z);
          float ys = cyan ? AMPL * sn : -AMPL * sn;
          float dd = y - ys;
          float R = R0 * (1.0f + 0.42f * z);
          float q = fabsf(dd) / R;
          if (q <= 2.4f) {
            float body = sat((1.f - q) / 0.38f + 0.55f);
            float a = sat(body * (0.46f + 0.54f * fz));
            float nx = dd / R;
            float lit = sat(0.62f - 0.52f * nx);
            float sdx = (nx + 0.42f) * 1.9f;
            float spec = expf(-sdx * sdx);
            V col = mix(mix(cyan ? cyD : pkD, cyan ? cyM : pkM, sat(fz * 1.25f)),
                        cyan ? cyB : pkB,
                        sat(0.20f * fz + 0.55f * lit * (0.35f + 0.65f * fz)));
            col = mix(col, cyan ? cyW : pkW, sat(spec * (0.15f + 0.72f * fz)));
            if (z < 0.f)
              col = mix(col, shadow, 0.30f) * 0.86f;
            over_local(e0, e1, e2, ea, col, a);
            float hs = R * 2.9f + 0.022f;
            float hg = float(glow(double(dd) / double(hs))) *
                       (0.22f + 0.55f * fz) * 0.42f;
            h0 += float(col.r) * hg;
            h1 += float(col.g) * hg;
            h2 += float(col.b) * hg;
          }
          float yn = cyan ? AMPL * s_m : -AMPL * s_m;
          float dxn = dxr, dyn = y - yn;
          float rn = RN * (1.0f + 0.30f * z);
          float dn2 = dxn * dxn + dyn * dyn;
          if (dn2 <= rn * rn * 1.44f) {
            float qn = sqrtf(dn2) / rn;
            float aN = sat((1.f - qn) * 4.5f + 0.42f) * (0.55f + 0.45f * fz);
            float nx = dxn / rn, ny = dyn / rn;
            float nz = sqrtf(max(0.f, 1.f - min(1.f, qn * qn)));
            float diff = sat(nx * -0.42f + ny * -0.55f + nz * 0.72f);
            float spec =
                powf(sat(nx * -0.28f + ny * -0.36f + nz * 0.89f), 22.f);
            float rim = powf(1.f - nz, 3.f) * fz;
            V col = mix(cyan ? cyD : pkD, cyan ? cyM : pkM,
                        sat(0.18f + 0.62f * diff * (0.45f + 0.55f * fz)));
            col = col + (cyan ? cyB : pkB) * (0.22f * rim + 0.55f * spec);
            col = mix(col, cyan ? cyW : pkW, sat(spec * (0.25f + 0.60f * fz)));
            if (z < 0.f)
              col = mix(col, shadow, 0.32f) * 0.82f;
            over_local(e0, e1, e2, ea, col, aN);
            float hg = expf(-dn2 / (rn * rn * 5.f + 0.004f)) *
                       (0.20f + 0.40f * fz) * 0.35f;
            h0 += float(col.r) * hg;
            h1 += float(col.g) * hg;
            h2 += float(col.b) * hg;
          }
        }

        glowAvg[0] += h0;
        glowAvg[1] += h1;
        glowAvg[2] += h2;
        if (ea > 0.02f && ccx_noise(u * 5 + 11, v * 5 + 23) < double(ea) * 1.40) {
          mask |= 1 << pos[m];
          fgE[0] += e0;
          fgE[1] += e1;
          fgE[2] += e2;
          wsum += ea;
        }
      }

      float xc = ((float(i) + 0.5f) / float(W) * 2.f - 1.f) * P;
      float yc = (float(j) + 0.5f) / float(H) * 2.f - 1.f;
      V bgc = mix(V{6, 3, 14}, V{16, 7, 32}, sat((yc + 1.f) * 0.5f));
      bgc = bgc * (0.86f + 0.14f * sat(1.f - fabsf(yc) * 1.25f));
      bgc = bgc + purple * (0.17f * glow(double(yc) * 1.35)) +
             V{72, 32, 116} * (0.12f * glow(double(yc) * 0.85));
      bgc = bgc + mix(aqua, pink, sat(0.5f + 0.5f * sinf(K * xc - om * 0.5f))) *
                      (0.055f * glow(double(yc) * 2.1));
      double hs = ccx_noise(i * 7 + 41, j * 11 + 19);
      if (hs > 0.972) {
        double tw = 0.35 + 0.65 * sq(0.5 + 0.5 * sin(0.9 * tt + hs * 310.0));
        float sb = float((0.16 + 0.50 * tw) * (hs - 0.972) / 0.028);
        bgc = bgc + mix(aqua, pink, float(ccx_noise(i + 9, j + 3))) *
                        (sb * (0.45f + 0.55f * sat((1.f - fabsf(yc)) * 1.4f)));
      }
      V bg = bgc + V{glowAvg[0], glowAvg[1], glowAvg[2]} * (0.92 / 8.0);
      if (mask) {
        int code = 0x2800 + mask;
        p[0] = code & 255;
        p[1] = code >> 8;
        if (wsum > 1e-9)
          put(p + 4, V{fgE[0], fgE[1], fgE[2]} * (1.0 / wsum));
      }
      put(p + 7, bg);
    }
  }
}
} // namespace

extern "C" void ccx_world(U *cells, int w, int h, double t, double turn,
                          int kind) {
  if (kind == 4) {
    sakura(cells, w, h, t, turn);
    return;
  }
  if (kind == 5) {
    dna(cells, w, h, t, turn);
    return;
  }
  double aspect = w / (h * 2.5);
  double spin = .29 * sin(t * .51) + turn * .44 - .32;
  double cs = cos(spin), ss = sin(spin);
  for (int j = 0; j < h; j++)
    for (int i = 0; i < w; i++) {
      U *p = cells + 11 * (static_cast<std::size_t>(j) * w + i);
      V back{}, front{};
      double weight = 0;
      int dots = 0;
      for (int m = 0; m < 8; m++) {
        int u = i * 2 + (m & 1), v = j * 4 + m / 2;
        double X = ((u + .5) / w - 1) * aspect, Y = (v + .5) / (2 * h) - 1;
        double x = X * cs + Y * ss, y = Y * cs - X * ss;
        double r = hypot(x, y), noise = ccx_noise(u, v);
        V bg{}, fg{};
        double k = 0;
        if (kind == 0 || kind == 1) {
          double R = kind == 0 ? .465 : .575, d = r / R;
          V rim = mix(aqua, pink, .56 + .52 * (x - y) / R);
          bg = purple * (.22 * glow((d - 1) * 1.6)) +
               rim * (.28 * glow((d - 1) * 6));
          double q = hypot(x, y * 3.72) / R;
          if (d < 1) {
            double z = sqrt(1 - sq(d)), ax = atan2(x, R * z), ay = asin(y / R);
            double swirl = ay * 15 + 1.1 * sin(ax * 3 + 2 * t + ay * 6) +
                           1.9 * cos(ax + t * .91 - 4 * ay) +
                           .3 * cos(17 * ax + t + 3 * ay);
            double stripes =
                .5 + .5 * cos(swirl + 1.4 * sin(ay * 2.8 + t * .46));
            double split = sat(.54 - .8 * y / R + .25 * sin(ax - t * .69));
            V ocean = mix(purple, mix(aqua, pink, split),
                          .61 + .36 * sin(ay * 4 + ax - t * .8));
            double lit = sat(-.75 * x / R - .7 * y / R + .21 * z);
            double fres = pow(d, 8.);
            double band = glow((stripes - .6) * 4);
            k = (.06 + lit * (.34 + .34 * stripes + .36 * band) + .44 * fres);
            fg = ocean * (.66 + .56 * stripes) + rim * (.65 * fres) +
                 pale * (.25 * band * lit);
            bg = ocean * (.022 + lit * (.13 + .11 * stripes)) +
                 rim * (fres * .5);
            if (d > .972) {
              k = 1.2;
              fg = rim + pale * .4;
            }
          }
          if (q > 1.18 && q < 3.12 && (y > 0 || d > 1)) {
            double arc = atan2(y * 3.72, x),
                   ang = arc - t * (1.4 / q) - .7 * turn;
            double a = .52 + .48 * cos(ang * 4 + 5 * q);
            double fine = .48 + .45 * sin(27 * q + .4 * sin(ang * 3));
            double g = glow((q - 1.53) * 7) + .84 * glow((q - 1.96) * 10) +
                       .6 * glow((q - 2.48) * 33);
            double ring = glow((q - 1.35) * 52) + glow((q - 2.2) * 60) +
                          glow((q - 2.84) * 83);
            double lum = (g * (.58 + .39 * fine) + ring) * (.62 + .38 * a);
            V hue = mix(aqua, pink,
                        sat(.5 + .34 * x / R + .25 * sin(7 * q + 2 * t)));
            k = max(k, lum * 1.2);
            fg = hue * (.74 + .64 * lum) + pale * (.52 * lum);
            bg = bg + hue * (.17 * lum + .055 * g);
          }
          if (d > 1 && k < .15) {
            double ang = atan2(y, x) + t * .17;
            double aur =
                (.36 + .32 * sin(11 * ang + 2 * t) + .19 * cos(26 * ang)) *
                glow((d - 1) * 3);
            fg = rim;
            k += aur;
          }
        } else if (kind == 2) {
          // A lateral sweep of two streams around a moving read head.
          double x = X / aspect;
          for (int n = 0; n < 2; n++) {
            double s = n ? 1. : -1.;
            double z = x * 5.4 - t * .9 + s * 1.7;
            double center = .11 * sin(z * 1.3) - s * .13 +
                            .26 * cos(3.1 * x + t * .7 + turn);
            double width = .054 + (.42 + .12 * sin(t)) *
                                      sq(sin(4.3 * x - t * .5 + 2.1 * s));
            double b = (Y - center) / width;
            double trace = .4 + .5 * cos(23 * b + x * 4 + t * 1.6);
            double lum =
                (glow(b) * (.28 + .52 * trace) +
                 .68 * glow((abs(b) - .92) * 7) + .86 * glow((b - .16) * 14)) *
                (.8 + .28 * cos(z * 2));
            V c =
                mix(n ? pink : aqua, purple, .3 + .3 * cos(t * .8 + x * 5 + b));
            if (lum > k)
              fg = c + pale * (.39 * lum), k = lum;
            bg = bg + c * (.15 * lum + .055 * glow(1.8 * (Y - center)));
          }
        }
        if (kind == 3) {
          // A cut-relief terrain, traced from back to front.
          double sunX = turn;
          double rad = hypot(X - aspect * sunX, Y + .2);
          V sun = mix(pink, blush, sat(-Y));
          bg = purple * (.19 * glow((Y - .06) * 2)) +
               pink * (.17 * glow((X - aspect * sunX) * .52));
          if (rad < .51) {
            fg = sun;
            k = 1.2;
            bg = sun * .48;
            if (hypot(X - aspect * sunX - .13, Y + .27) < .47) {
              k = .01;
              bg = purple * .14;
            }
          }
          bg = bg + sun * (.46 * glow((rad - .51) * 8));
          if (rad < .52 && rad > .49)
            k = 1.2, fg = sun + ice * .26;
          for (int l = 0; l < 4; l++) {
            double z = X + t * .043 * (l + 1) + l * 3.3;
            double line = .12 + l * .208 + .15 * sin(z * 1.6) +
                          .07 * sin(7 * z) + .028 * cos(15 * z) +
                          .019 * sin(26 * z);
            if (Y > line) {
              double g = Y - line;
              fg = mix(purple, aqua, .85 - l * .23) +
                   pink * (.4 * glow((X - aspect * sunX) * .6));
              k = (.72 * glow(17 * g) + .31 * glow(4 * g)) *
                  (.83 + .14 * cos(50 * z - 23 * Y));
              bg = fg * ((.3 - .066 * l) * (.51 + glow(g * 6)));
            }
          }
        }
        if (k < .045 && ccx_noise(u + 121, v + 16) > .989) {
          k = .21 + .69 * sq(.5 + .5 * sin(noise * 31 + t * 1.7));
          fg = mix(aqua, pink, noise);
        }
        if (kind != 3) {
          double fade = sat(6 * (1 - abs(X / aspect))) * sat(6 * (1 - abs(Y)));
          bg = bg * fade;
          k *= fade;
        }
        back = back + bg * .125;
        if (noise < k && k > .07) {
          int pos[] = {0, 3, 1, 4, 2, 5, 6, 7};
          dots |= 1 << pos[m];
          front = front + fg * (k * sat(.34 + k));
          weight += k;
        }
      }
      if (dots) {
        p[0] = dots;
        p[1] = 0x28;
        put(p + 4, front * (1. / weight));
      }
      put(p + 7, V{double(p[7]), double(p[8]), double(p[9])} + back);
    }
}
