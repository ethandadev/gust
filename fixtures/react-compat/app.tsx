import React, { useState } from "react";
import { createRoot } from "react-dom/client";

function App() {
  const [count, setCount] = useState(0);
  return <main><h1>React compatibility</h1><button id="counter" style={{width: 200, height: 80, background: count ? "rgb(20, 180, 60)" : "rgb(40, 80, 200)"}} onClick={() => setCount(count + 1)}>Count: {count}</button></main>;
}

createRoot(document.getElementById("root")!).render(<App />);
