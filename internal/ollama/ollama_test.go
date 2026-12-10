package ollama

import "testing"

func TestParseDecisionJSONVariants(t *testing.T) {
	raw := `<think>Strong bid imbalance (+0.65) and negative basis (-4 bps) on KXBTCPERP.</think>
` + "```json\n" + `{
  "action": "long",
  "confidence": 82,
  "entry_style": "maker",
  "target_price": 4.7552,
  "take_profit_bps": 35,
  "stop_loss_bps": 22,
  "reasoning": "Strong bid support and perp trading at slight discount to reference."
}
` + "```"

	dec, err := ParseDecisionJSON(raw)
	if err != nil {
		t.Fatalf("ParseDecisionJSON failed: %v", err)
	}
	if dec.Action != "LONG" {
		t.Fatalf("expected LONG, got %s", dec.Action)
	}
	if dec.Confidence != 0.82 {
		t.Fatalf("expected normalized confidence 0.82, got %.2f", dec.Confidence)
	}
	if dec.EntryStyle != "MAKER" {
		t.Fatalf("expected MAKER, got %s", dec.EntryStyle)
	}

	dec2, err := ParseDecisionJSON(`{"action":"SHORT","confidence":0.71,"entry_style":"TAKER","reasoning":"Heavy ask sweep"}`)
	if err != nil {
		t.Fatalf("ParseDecisionJSON plain failed: %v", err)
	}
	if dec2.Action != "SHORT" || dec2.Confidence != 0.71 {
		t.Fatalf("unexpected dec2: %+v", dec2)
	}
}
