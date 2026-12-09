// 휴대폰 원격 접속 페이지 찍기(tools/remote-shots.sh가 부른다).
// 사용: node remote-shots.cjs <주소> <연결 코드> <출력 폴더>
const { chromium } = require("playwright");

(async () => {
  const [base, code, out] = process.argv.slice(2);
  const browser = await chromium.launch();
  const ctx = await browser.newContext({
    viewport: { width: 390, height: 844 },
    deviceScaleFactor: 1,
    isMobile: true,
    hasTouch: true,
    locale: "ko-KR",
    colorScheme: "dark",
  });
  const page = await ctx.newPage();
  page.on("pageerror", (e) => console.error("page error:", e.message));
  const shot = async (name) => {
    await page.waitForTimeout(600);
    await page.screenshot({ path: `${out}/${name}.png` });
  };

  // 연결: QR 주소(#pair=코드)로 열고 기기 이름을 적는다.
  await page.goto(`${base}/#pair=${code}`);
  await page.fill("input[maxlength='40']", "아이폰");
  await page.getByRole("button", { name: "연결" }).click();
  await page.getByText("쇼핑몰").waitFor();
  await shot("remote-home");

  // 새 워크스페이스 만들기 화면.
  await page.getByRole("button", { name: "+ 새 워크스페이스" }).click();
  await page.fill("input[maxlength='80']", "결제 서비스");
  await page.fill("input[maxlength='64']", "payments");
  await page.getByRole("button", { name: "복제", exact: true }).click();
  await page.fill("input[placeholder^='https://']", "https://github.com/acme/payments.git");
  await shot("remote-create");

  // 데모 워크스페이스의 확인 요청.
  await page.getByRole("button", { name: "뒤로" }).click();
  await page.getByText("쇼핑몰").click();
  await page.getByRole("button", { name: "허용" }).first().waitFor();
  await shot("remote-inbox");

  await browser.close();
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
