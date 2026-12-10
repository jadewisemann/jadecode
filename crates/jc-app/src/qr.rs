//! 짝짓기 주소를 QR로 그린다. 확대해도 흐려지지 않게 모듈마다 사각형 경로를 쓴 SVG로 만든다.
//! 화면 색과 상관없이 흰 바탕에 검은 모듈이다(휴대폰 카메라가 읽기 쉬운 대비).

/// QR 둘레에 두는 빈칸(모듈 수). 표준이 권하는 4칸이다.
const QUIET: usize = 4;

/// `data`를 담은 QR의 SVG 마크업. 너무 길어 QR에 담을 수 없으면 `None`.
pub fn svg_markup(data: &str) -> Option<String> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let w = code.width();
    let side = w + QUIET * 2;
    let colors = code.to_colors();
    let mut path = String::new();
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = (i % w + QUIET, i / w + QUIET);
            path.push_str(&format!("M{x} {y}h1v1h-1z"));
        }
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {side} {side}\" \
         shape-rendering=\"crispEdges\"><rect width=\"{side}\" height=\"{side}\" fill=\"#fff\"/>\
         <path d=\"{path}\" fill=\"#000\"/></svg>"
    ))
}

/// QR 모듈 배열(시험용): 한 변의 모듈 수와 검은 칸 여부.
pub fn modules(data: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let w = code.width();
    Some((
        w,
        code.to_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_uri_fits_and_draws() {
        let uri = "jadecode://pair?host=100.101.102.103&port=7810&ws=ws_0123456789abcdef&v=2#code=ABCDEFGHJKMNPQRS";
        let svg = svg_markup(uri).expect("QR");
        assert!(svg.starts_with("<svg"));
        let (w, dark) = modules(uri).unwrap();
        assert_eq!(dark.len(), w * w);
        // 모든 검은 칸이 경로 하나에 하나씩 들어간다.
        assert_eq!(
            svg.matches("h1v1h-1z").count(),
            dark.iter().filter(|d| **d).count()
        );
        // 왼쪽 위 찾기 무늬의 모서리는 검다.
        assert!(dark[0]);
        assert!(svg.contains(&format!("M{QUIET} {QUIET}h1v1h-1z")));
    }

    #[test]
    fn too_long_is_none() {
        assert!(svg_markup(&"x".repeat(8000)).is_none());
    }
}
